//! Write-time template updates.
//!
//! When script writes change only public members that are read by recorded
//! element bindings, the bound properties are re-evaluated and written into
//! the retained tree in place. The template is not rebuilt and the retained
//! tree is not diffed; the patched nodes go through the targeted restyle.
//! Recorded child-prop bindings instead queue a child-subtree refresh at paint,
//! preserving the parent template and the last painted geometry during input.
//! Those refreshes use conservative structural reconciliation.
//! Any member read by something a binding does not cover (a `{#if}`
//! condition, a structural loop change, or an unkeyed loop
//! body) leaves the frame on the narrow rebuild path.

use super::*;
use mesh_core_scripting::LocaleBoundState;

/// A node to patch, addressed by its child-index path from the root.
type NodePath = Vec<usize>;

#[derive(Default)]
pub(super) struct TemplateBindingIndex {
    readers: HashMap<Arc<str>, HashMap<String, Vec<NodePath>>>,
    list_readers: HashMap<Arc<str>, HashMap<String, Vec<usize>>>,
    /// Lists by the iterable of a state-reading loop inside their items.
    inner_loop_readers: HashMap<Arc<str>, HashMap<String, Vec<usize>>>,
    lists: Vec<IndexedTemplateList>,
    components: Vec<(NodePath, super::composition::ComponentPropRecipe)>,
    component_readers: HashMap<String, HashMap<String, Vec<usize>>>,
}

struct IndexedTemplateList {
    instance: Arc<str>,
    list: Arc<mesh_core_elements::KeyedTemplateList>,
    items: Vec<Vec<NodePath>>,
    values: Vec<serde_json::Value>,
}

/// What a subtree replaced at the next paint may change.
const REPLACED_SUBTREE: mesh_core_elements::ChangeClass = mesh_core_elements::ChangeClass::LAYOUT
    .union(mesh_core_elements::ChangeClass::PAINT)
    .union(mesh_core_elements::ChangeClass::HIT)
    .union(mesh_core_elements::ChangeClass::A11Y);

/// A keyed list item to build again at the next paint because an inner loop's
/// keys changed. Built from the item's newest value in the binding index.
pub(super) struct KeyedItemRebuild {
    /// Path of the item's first node; its nodes are consecutive siblings.
    pub(super) first: NodePath,
    len: usize,
    list: usize,
    item: usize,
    loop_start: usize,
}

impl TemplateBindingIndex {
    pub(super) fn build(
        tree: &WidgetNode,
        recipes: &HashMap<Arc<str>, super::composition::ComponentPropRecipe>,
    ) -> Self {
        fn collect(
            node: &WidgetNode,
            path: &mut NodePath,
            index: &mut TemplateBindingIndex,
            lists: &mut HashMap<usize, usize>,
            recipes: &HashMap<Arc<str>, super::composition::ComponentPropRecipe>,
        ) {
            mesh_core_elements::frame_work::visit(
                mesh_core_elements::frame_work::Pass::BindingTargetDiscovery,
            );
            if let Some(recipe) = node
                .memo_instance()
                .and_then(|instance| recipes.get(instance))
            {
                let component_index = index.components.len();
                for (_, expression) in recipe.props.bindings.iter() {
                    index
                        .component_readers
                        .entry(recipe.parent.clone())
                        .or_default()
                        .entry(expression.trim().to_owned())
                        .or_default()
                        .push(component_index);
                }
                index.components.push((path.clone(), recipe.clone()));
            }
            if let Some(bindings) = node.template_bindings() {
                for expression in bindings.expressions() {
                    index
                        .readers
                        .entry(Arc::clone(&bindings.instance_key))
                        .or_default()
                        .entry(expression.to_owned())
                        .or_default()
                        .push(path.clone());
                }
                if let Some(item) = &bindings.keyed_item {
                    let identity = Arc::as_ptr(&item.list) as usize;
                    let list_index = *lists.entry(identity).or_insert_with(|| {
                        let list_index = index.lists.len();
                        index
                            .list_readers
                            .entry(Arc::clone(&bindings.instance_key))
                            .or_default()
                            .entry(item.list.source.clone())
                            .or_default()
                            .push(list_index);
                        for inner in item.list.state_reading_loops() {
                            let lists = index
                                .inner_loop_readers
                                .entry(Arc::clone(&bindings.instance_key))
                                .or_default()
                                .entry(inner.iterable.clone())
                                .or_default();
                            if lists.last() != Some(&list_index) {
                                lists.push(list_index);
                            }
                        }
                        index.lists.push(IndexedTemplateList {
                            instance: Arc::clone(&bindings.instance_key),
                            list: Arc::clone(&item.list),
                            items: vec![Vec::new(); item.list.keys.len()],
                            values: vec![serde_json::Value::Null; item.list.keys.len()],
                        });
                        list_index
                    });
                    let list = &mut index.lists[list_index];
                    if list.items[item.index].is_empty() {
                        // Nodes of nested loops bind inner locals over the
                        // item's, which may shadow its name.
                        list.values[item.index] = bindings
                            .locals
                            .as_ref()
                            .map(|locals| locals.outermost().1.clone())
                            .unwrap_or_default();
                    }
                    list.items[item.index].push(path.clone());
                }
            }
            for (child_index, child) in node.children.iter().enumerate() {
                path.push(child_index);
                collect(child, path, index, lists, recipes);
                path.pop();
            }
        }
        let mut index = Self::default();
        collect(
            tree,
            &mut Vec::new(),
            &mut index,
            &mut HashMap::new(),
            recipes,
        );
        index
    }
}

impl IndexedTemplateList {
    /// Whether an enclosing loop binds `member` as a local, so the list's
    /// source is that local rather than the state member.
    fn shadows_member(&self, tree: &WidgetNode, member: &str) -> bool {
        let Some(path) = self.items.iter().flatten().next() else {
            return true;
        };
        node_at_path(tree, path)
            .and_then(WidgetNode::template_bindings)
            .and_then(|bindings| bindings.locals.as_ref())
            .is_none_or(|locals| {
                locals
                    .keys()
                    .any(|name| name == member && *name != self.list.item_name)
            })
    }
}

impl FrontendSurfaceComponent {
    /// Start a dispatch that moves the retained tree out of `last_tree`.
    /// Handler writes during it cannot be patched against a missing tree, so
    /// they wait for [`Self::end_held_tree_dispatch`]. Returns whether this
    /// call owns the deferral; a nested dispatch leaves it to the outer one,
    /// whose tree is the real one.
    pub(super) fn begin_held_tree_dispatch(&mut self) -> bool {
        if self.held_tree_template_writes.is_some() {
            return false;
        }
        self.held_tree_template_writes = Some(Vec::new());
        true
    }

    /// Finish the dispatch begun by [`Self::begin_held_tree_dispatch`] once
    /// the retained tree is back: patch the deferred writes, or fall back to
    /// the narrow rebuild they would have taken.
    pub(super) fn end_held_tree_dispatch(&mut self, owner: bool) {
        if !owner {
            return;
        }
        let Some(instance_keys) = self.held_tree_template_writes.take() else {
            return;
        };
        if !instance_keys.is_empty() && !self.try_patch_template_writes(&instance_keys) {
            self.invalidate_script_state_narrow();
        }
    }

    /// Queue `instance_key`'s template writes for the end of the current
    /// held-tree dispatch. Returns `false` when no dispatch holds the tree.
    pub(super) fn defer_template_patch_while_tree_held(&mut self, instance_key: &str) -> bool {
        let Some(pending) = self.held_tree_template_writes.as_mut() else {
            return false;
        };
        if !pending.iter().any(|key| key == instance_key) {
            pending.push(instance_key.to_string());
        }
        true
    }

    /// Apply pending service fields and public-member writes of `instance_keys` by patching
    /// the bindings that read them. Returns `false` without publishing a partial tree when
    /// any write needs the template rebuild.
    pub(super) fn try_patch_template_writes(&mut self, instance_keys: &[String]) -> bool {
        if (instance_keys.is_empty()
            && self.pending_service_template_nodes.is_none()
            && self.pending_service_binding_readers.is_empty())
            || self.surface_exiting
            || self.surface_entering
            || self.template_patch_recovery_pending.get()
        {
            return false;
        }
        #[cfg(test)]
        if self.force_full_template_build || std::env::var_os("MESH_RESIZE_FORCE_REBUILD").is_some()
        {
            return false;
        }
        let Some(tree) = self.last_tree.as_ref() else {
            return false;
        };

        let mut readers = self.pending_service_binding_readers.clone();
        let mut module_ids: HashMap<String, String> = HashMap::new();
        {
            let runtimes = self.runtimes.lock().unwrap();
            for instance_key in instance_keys {
                let Some(runtime) = runtimes.get(instance_key.as_str()) else {
                    return false;
                };
                if !runtime.script_ctx.dirty_state_affects_template() {
                    continue;
                }
                let Some((expressions, _members)) =
                    runtime.script_ctx.template_expressions_reading_changes()
                else {
                    return false;
                };
                if expressions.iter().any(|source| {
                    runtime
                        .unpatchable_template_expressions
                        .contains(source.trim())
                }) {
                    return false;
                }
                readers
                    .entry(instance_key.clone())
                    .or_default()
                    .extend(expressions);
                module_ids.insert(instance_key.clone(), runtime.module_id.clone());
            }
        }
        if readers.is_empty() {
            return false;
        }
        if self.pending_service_template_nodes.is_some()
            && self.pending_service_binding_readers.is_empty()
        {
            return false;
        }
        {
            let runtimes = self.runtimes.lock().unwrap();
            for (instance_key, runtime) in runtimes.iter() {
                if !runtime.script_ctx.state().is_dirty()
                    || instance_keys.iter().any(|key| key == instance_key.as_ref())
                {
                    continue;
                }
                if let Some((expressions, _)) =
                    runtime.script_ctx.template_expressions_reading_changes()
                {
                    readers
                        .entry(instance_key.to_string())
                        .or_default()
                        .extend(expressions);
                }
            }
            for (instance_key, expressions) in &readers {
                let Some(runtime) = runtimes.get(instance_key.as_str()) else {
                    return false;
                };
                if expressions.iter().any(|source| {
                    runtime
                        .unpatchable_template_expressions
                        .contains(source.trim())
                }) {
                    return false;
                }
                module_ids.insert(instance_key.clone(), runtime.module_id.clone());
            }
        }

        let mut targets: Vec<NodePath> = Vec::new();
        let mut list_targets = HashSet::new();
        let mut inner_loop_targets = HashSet::new();
        let mut component_targets = HashSet::new();
        for (instance, expressions) in &readers {
            for expression in expressions {
                let bindings = self
                    .template_binding_index
                    .readers
                    .get(instance.as_str())
                    .and_then(|readers| readers.get(expression));
                let lists = self
                    .template_binding_index
                    .list_readers
                    .get(instance.as_str())
                    .and_then(|readers| readers.get(expression));
                let components = self
                    .template_binding_index
                    .component_readers
                    .get(instance)
                    .and_then(|readers| readers.get(expression.trim()));
                let inner_loops = self
                    .template_binding_index
                    .inner_loop_readers
                    .get(instance.as_str())
                    .and_then(|readers| readers.get(expression.trim()));
                let expected = self
                    .runtimes
                    .lock()
                    .unwrap()
                    .get(instance.as_str())
                    .and_then(|runtime| {
                        runtime
                            .component_prop_binding_counts
                            .get(expression.trim())
                            .copied()
                    })
                    .unwrap_or(0);
                if expected != components.map_or(0, Vec::len) {
                    return false;
                }
                if bindings.is_none()
                    && lists.is_none()
                    && components.is_none()
                    && inner_loops.is_none()
                {
                    return false;
                }
                if let Some(inner_loops) = inner_loops {
                    inner_loop_targets.extend(inner_loops.iter().copied());
                }
                if let Some(components) = components {
                    component_targets.extend(components.iter().copied());
                }
                if let Some(bindings) = bindings {
                    targets.extend(bindings.iter().cloned());
                }
                if let Some(lists) = lists {
                    list_targets.extend(lists.iter().copied());
                }
            }
        }
        self.template_expression_failures_this_pass
            .borrow_mut()
            .clear();
        let mut refreshed_lists = Vec::new();
        let mut refreshed_bindings = HashMap::new();
        let mut rebuilt_items = Vec::new();
        let mut evaluated_expressions: HashSet<(String, String)> = HashSet::new();
        for &list_index in list_targets.union(&inner_loop_targets) {
            let list = &self.template_binding_index.lists[list_index];
            let instance = list.instance.as_ref();
            let Some(state) = self.runtime_state(instance) else {
                return false;
            };
            let Some(module_id) = module_ids.get(instance) else {
                return false;
            };
            let bound = LocaleBoundState::with_localized_misses(
                &state,
                self.locale.module_translator(translator_module_id(module_id)),
                self.localized_misses_handle(instance),
            );
            // A list read straight from a member whose writes were all
            // item-local visits only the written items.
            let item_delta = mesh_core_frontend::keyed_template_list_member(&list.list)
                .filter(|member| !list.shadows_member(tree, member))
                .and_then(|member| {
                    let runtimes = self.runtimes.lock().unwrap();
                    let changed = runtimes
                        .get(instance)?
                        .script_ctx
                        .changed_list_items(member)?
                        .to_vec();
                    Some(changed)
                });
            let changed_items = match item_delta {
                _ if !list_targets.contains(&list_index) => Some(Vec::new()),
                Some(changed) => mesh_core_frontend::refresh_keyed_template_items(
                    &list.list,
                    &bound,
                    instance,
                    Some(&*self),
                    &list.values,
                    &changed,
                ),
                None => mesh_core_frontend::refresh_keyed_template_list(
                    &list.list,
                    &bound,
                    instance,
                    Some(&*self),
                    &list.values,
                )
                .map(|items| items.into_iter().enumerate().collect()),
            };
            let Some(mut changed_items) = changed_items else {
                return false;
            };
            // A state-reading inner loop may change any item, including one
            // whose own value did not.
            let inner_loops_changed = inner_loop_targets.contains(&list_index);
            if inner_loops_changed {
                let refreshed: HashSet<_> =
                    changed_items.iter().map(|(index, _)| *index).collect();
                changed_items.extend(
                    (0..list.values.len())
                        .filter(|index| !refreshed.contains(index))
                        .map(|index| (index, list.values[index].clone())),
                );
                evaluated_expressions.extend(
                    list.list
                        .state_reading_loops()
                        .map(|inner| (instance.to_owned(), inner.iterable.clone())),
                );
            }
            let mut changes = Vec::new();
            for (index, value) in changed_items {
                if list.values[index] == value && !inner_loops_changed {
                    continue;
                }
                if list.list.nested {
                    let rebound = self.rebind_nested_item(tree, list, index, &bound, &value);
                    // The build shows a failed inner loop as empty and reports it.
                    if !self
                        .template_expression_failures_this_pass
                        .borrow()
                        .is_empty()
                    {
                        return false;
                    }
                    let Some(locals) = rebound else {
                        let Some(rebuild) = self.keyed_item_rebuild(tree, list_index, index) else {
                            return false;
                        };
                        rebuilt_items.push(rebuild);
                        changes.push((index, value));
                        continue;
                    };
                    for (path, bindings) in locals {
                        refreshed_bindings.insert(path.clone(), bindings);
                        targets.push(path);
                    }
                    changes.push((index, value));
                    continue;
                }
                // Only top-level loops enter the keyed patch path.
                let locals = Arc::new(mesh_core_elements::TemplateLocals::bind(
                    None,
                    list.list.item_name.clone(),
                    value.clone(),
                ));
                for path in &list.items[index] {
                    let Some(bindings) =
                        node_at_path(tree, path).and_then(WidgetNode::template_bindings)
                    else {
                        return false;
                    };
                    let mut next = (**bindings).clone();
                    next.locals = Some(Arc::clone(&locals));
                    refreshed_bindings.insert(path.clone(), Arc::new(next));
                    targets.push(path.clone());
                }
                changes.push((index, value));
            }
            refreshed_lists.push((list_index, changes));
        }
        targets.sort_unstable();
        targets.dedup();
        let mut component_targets: Vec<_> = component_targets.into_iter().collect();
        component_targets.sort_by(|a, b| {
            self.template_binding_index.components[*a]
                .0
                .cmp(&self.template_binding_index.components[*b].0)
        });
        targets.retain(|path| {
            !component_targets
                .iter()
                .any(|index| path.starts_with(&self.template_binding_index.components[*index].0))
        });

        let mut tree = self.last_tree.take().expect("checked above");
        let mut staged = Vec::with_capacity(targets.len());
        let mut states: HashMap<String, Arc<mesh_core_scripting::ScriptState>> = HashMap::new();
        let mut patched = HashSet::new();
        let mut changes = mesh_core_elements::FrameDirty::default();
        let mut dependencies_changed = false;
        for path in &targets {
            let Some(mut node) = node_at_path(&tree, path).cloned() else {
                continue;
            };
            if let Some(bindings) = refreshed_bindings.get(path) {
                node.set_template_bindings(Arc::clone(bindings));
            }
            let Some(instance_key) = node.template_bindings().map(|bindings| {
                let instance_key = bindings.instance_key.to_string();
                for expression in bindings.expressions() {
                    evaluated_expressions
                        .insert((instance_key.clone(), expression.trim().to_owned()));
                }
                instance_key
            }) else {
                continue;
            };
            let state = match states.get(&instance_key) {
                Some(state) => Arc::clone(state),
                None => {
                    let Some(state) = self.runtime_state(&instance_key) else {
                        self.last_tree = Some(tree);
                        return false;
                    };
                    states.insert(instance_key.clone(), Arc::clone(&state));
                    state
                }
            };
            if !module_ids.contains_key(&instance_key) {
                let runtimes = self.runtimes.lock().unwrap();
                let Some(runtime) = runtimes.get(instance_key.as_str()) else {
                    self.last_tree = Some(tree);
                    return false;
                };
                module_ids.insert(instance_key.clone(), runtime.module_id.clone());
            }
            let module_id = &module_ids[&instance_key];
            let bound = LocaleBoundState::with_localized_misses(
                &state,
                self.locale
                    .module_translator(translator_module_id(module_id)),
                self.localized_misses_handle(&instance_key),
            );
            let patch =
                mesh_core_frontend::patch_template_bindings(&mut node, &bound, Some(&*self));
            dependencies_changed |= patch.dependencies_changed;
            if patch.changed() {
                patched.insert(node.id);
                changes.mark(node.id, patch.change);
            }
            staged.push((path.clone(), node));
        }
        let mut component_stages = Vec::new();
        let mut component_targets: Vec<_> = component_targets.into_iter().collect();
        component_targets.sort_by(|a, b| {
            self.template_binding_index.components[*a]
                .0
                .cmp(&self.template_binding_index.components[*b].0)
        });
        for target in component_targets {
            let (path, mut recipe) = self.template_binding_index.components[target].clone();
            // An affected ancestor rebuilds all nested references using the
            // refreshed runtime state. Do not publish an old descendant over it.
            if component_stages.iter().any(
                |(ancestor, _): &(NodePath, super::composition::ComponentPropRecipe)| {
                    path.starts_with(ancestor)
                },
            ) {
                continue;
            }
            let Some(state) = self.runtime_state(&recipe.parent) else {
                self.last_tree = Some(tree);
                return false;
            };
            for (name, source) in recipe.props.bindings.clone().iter() {
                evaluated_expressions.insert((recipe.parent.clone(), source.trim().to_owned()));
                let Ok(expression) = mesh_core_expression::compile_expression(source) else {
                    self.last_tree = Some(tree);
                    return false;
                };
                let result =
                    mesh_core_frontend::FrontendCompositionResolver::evaluate_template_expression(
                        self,
                        &recipe.parent,
                        &expression,
                        &serde_json::Map::new(),
                    );
                let Some(result) = result else {
                    self.last_tree = Some(tree);
                    return false;
                };
                mesh_core_elements::VariableStore::record_template_service_reads(
                    &*state,
                    &result.service_reads,
                );
                if !result.failed {
                    recipe.props.values.insert_value(name.clone(), result.value);
                }
            }
            component_stages.push((path, recipe));
        }
        component_stages.sort_by(|a, b| a.0.cmp(&b.0));
        let mut replaced_paths: Vec<NodePath> = Vec::new();
        for (path, recipe) in component_stages {
            if replaced_paths
                .iter()
                .any(|ancestor| path.starts_with(ancestor))
            {
                continue;
            }
            let Some(node) = node_at_path(&tree, &path) else {
                continue;
            };
            let previous = self
                .template_binding_index
                .components
                .iter()
                .find(|(component_path, _)| *component_path == path)
                .map(|(_, previous)| previous);
            if let Some(instance) = node.memo_instance().map(|instance| instance.to_string())
                && let Some(previous) = previous
                && let Some(child_patches) = self.patch_child_props(
                    &tree,
                    &instance,
                    previous,
                    &recipe,
                    &mut evaluated_expressions,
                )
            {
                for (child_path, child, change, child_dependencies_changed) in child_patches {
                    dependencies_changed |= child_dependencies_changed;
                    if !change.is_empty() {
                        patched.insert(child.id);
                        changes.mark(child.id, change);
                    }
                    staged.push((child_path, child));
                }
                continue;
            }
            patched.insert(node.id);
            changes.mark(node.id, REPLACED_SUBTREE);
            self.pending_component_prop_refreshes
                .retain(|(target, _)| !target.starts_with(&path));
            if !self
                .pending_component_prop_refreshes
                .iter()
                .any(|(ancestor, _)| path.starts_with(ancestor))
            {
                self.pending_component_prop_refreshes
                    .push((path.clone(), recipe));
            }
            replaced_paths.push(path);
        }
        staged.sort_by(|a, b| a.0.cmp(&b.0));
        // Sorted paths put parents before descendants, so a staged parent
        // cannot overwrite a child that was committed earlier in this batch.
        let (owned_paths, nodes): (Vec<NodePath>, Vec<WidgetNode>) = staged.into_iter().unzip();
        let paths: Vec<&[usize]> = owned_paths.iter().map(Vec::as_slice).collect();
        let mut nodes = nodes.into_iter();
        mesh_core_elements::for_each_node_at_paths_mut(&mut tree, &paths, |_, node| {
            let next = nodes.next().expect("one staged node per path");
            self.disclosures.observe_patch(node, &next);
            *node = next;
        });
        for (list_index, changes) in refreshed_lists {
            let values = &mut self.template_binding_index.lists[list_index].values;
            for (index, value) in changes {
                values[index] = value;
            }
        }
        for rebuild in rebuilt_items {
            for offset in 0..rebuild.len {
                let mut path = rebuild.first.clone();
                *path.last_mut().expect("an item is never the root") += offset;
                if let Some(node) = node_at_path(&tree, &path) {
                    patched.insert(node.id);
                    changes.mark(node.id, REPLACED_SUBTREE);
                }
            }
            if !self
                .pending_keyed_item_rebuilds
                .iter()
                .any(|pending| pending.first == rebuild.first)
            {
                self.pending_keyed_item_rebuilds.push(rebuild);
            }
            self.component_subtrees_patched = true;
        }
        if !replaced_paths.is_empty() {
            self.component_subtrees_patched = true;
        }
        if dependencies_changed {
            self.node_service_field_deps = NodeServiceFieldDependencies::build(&tree);
        }
        self.last_tree = Some(tree);
        self.pending_service_template_nodes = None;
        self.pending_service_binding_readers.clear();

        let mut runtimes = self.runtimes.lock().unwrap();
        for instance_key in readers.keys() {
            if let Some(runtime) = runtimes.get_mut(instance_key.as_str()) {
                runtime.script_ctx.consume_template_changes();
            }
        }
        drop(runtimes);

        if !patched.is_empty() || !replaced_paths.is_empty() {
            for (id, change) in changes.iter() {
                self.frame_dirty.mark(id, change);
                self.patched_binding_layout |=
                    change.contains(mesh_core_elements::ChangeClass::LAYOUT);
            }
            self.patched_binding_nodes.extend(patched);
            // Like the narrow script path, leave the pixels valid: the retained
            // display list diffs the patched nodes' fingerprints and damages
            // only what they paint.
            self.animation_only_dirty = false;
            self.next_frame_only_dirty = false;
            self.dirty_types |= ComponentDirtyFlags::INTERACTION_RESTYLE;
            self.style_only_dirty = true;
        }
        self.reconcile_evaluated_template_expression_failures(&evaluated_expressions);
        true
    }
}

impl FrontendSurfaceComponent {
    /// The component whose template `instance` evaluates, with the manifest it
    /// is built under and whether its handlers name their instance. `None` for
    /// instances with no recorded import, such as slot contributions.
    fn template_source(
        &self,
        instance: &str,
    ) -> Option<(
        Arc<mesh_core_component::ComponentFile>,
        &mesh_core_module::Manifest,
        bool,
    )> {
        if instance == self.root_instance_key() {
            return Some((
                Arc::clone(&self.compiled.component),
                &self.compiled.manifest,
                false,
            ));
        }
        let recipes = self.component_prop_recipes.borrow();
        let recipe = recipes.get(instance)?;
        let (compiled, resolved) = self.file_component(recipe)?;
        Some((resolved.component, &compiled.manifest, true))
    }

    /// How to build item `item` of list `list` again without the rest of the
    /// template. `None` when its nodes cannot be told apart from their
    /// siblings, or its template is projected into another component.
    fn keyed_item_rebuild(
        &self,
        tree: &WidgetNode,
        list: usize,
        item: usize,
    ) -> Option<KeyedItemRebuild> {
        let indexed = &self.template_binding_index.lists[list];
        let first = indexed.items[item].first()?.clone();
        let mut owner = self.root_instance_key();
        let mut ancestor = tree;
        for &child in &first {
            ancestor = ancestor.children.get(child)?;
            owner = ancestor.memo_instance().unwrap_or(owner);
        }
        if owner != &*indexed.instance {
            return None;
        }
        let loop_start = ancestor
            .template_bindings()?
            .locals
            .as_deref()
            .and_then(outermost_origin)?
            .loop_start;
        let (component, _, _) = self.template_source(&indexed.instance)?;
        let len = mesh_core_frontend::replaceable_keyed_item_len(&component, loop_start)?;
        let siblings = indexed.items[item]
            .iter()
            .filter(|path| path.len() == first.len())
            .count();
        (siblings == len).then_some(KeyedItemRebuild {
            first,
            len,
            list,
            item,
            loop_start,
        })
    }

    /// Build each of `items` from the current state and put it in place of its
    /// old nodes. `false` when one could not be built or evaluated cleanly;
    /// the caller then builds the whole template.
    pub(super) fn replace_keyed_items(
        &mut self,
        tree: &mut WidgetNode,
        theme: &Theme,
        container: (f32, f32),
        items: Vec<KeyedItemRebuild>,
    ) -> bool {
        if items.is_empty() {
            return true;
        }
        self.template_expression_failures_this_pass
            .borrow_mut()
            .clear();
        let started = std::time::Instant::now();
        let mut built = Vec::with_capacity(items.len());
        for rebuild in &items {
            let indexed = &self.template_binding_index.lists[rebuild.list];
            let instance = indexed.instance.as_ref();
            let Some((component, manifest, namespaced)) = self.template_source(instance) else {
                return false;
            };
            let Some(state) = self.runtime_state(instance) else {
                return false;
            };
            let bound = LocaleBoundState::with_localized_misses(
                &state,
                self.locale.module_translator(&manifest.package.id),
                self.localized_misses_handle(instance),
            );
            let Some(mut nodes) = mesh_core_frontend::build_keyed_template_item(
                &component,
                manifest,
                theme,
                container,
                &indexed.list,
                rebuild.loop_start,
                rebuild.item,
                &indexed.values[rebuild.item],
                &bound,
                instance,
                self,
                namespaced,
            ) else {
                return false;
            };
            if let Some(source) =
                node_at_path(tree, &rebuild.first).and_then(WidgetNode::source_file)
            {
                for node in &mut nodes {
                    super::composition::annotate_source_file(node, source);
                }
            }
            built.push(nodes);
        }
        if !self
            .template_expression_failures_this_pass
            .borrow()
            .is_empty()
        {
            return false;
        }
        // An item keeps its node count, so replacing one never moves another.
        for (rebuild, nodes) in items.iter().zip(built) {
            let (&position, parent) = rebuild.first.split_last().expect("checked when queued");
            let mut nodes = Some(nodes);
            mesh_core_elements::for_each_node_at_paths_mut(tree, &[parent], |_, parent| {
                (*parent.children).splice(
                    position..position + rebuild.len,
                    nodes.take().expect("one parent per item"),
                );
            });
        }
        self.record_profiling_stage(
            mesh_core_debug::ProfilingStage::TreeBuild,
            started,
            Some("keyed_item"),
        );
        true
    }

    /// Bindings of an item of a nested keyed list, each node's locals rebound
    /// from `value` and what the inner loops now iterate; empty when neither
    /// changed. `None` when an inner loop's keys changed, so the item's shape
    /// needs a rebuild.
    fn rebind_nested_item(
        &self,
        tree: &WidgetNode,
        list: &IndexedTemplateList,
        index: usize,
        state: &dyn mesh_core_elements::VariableStore,
        value: &serde_json::Value,
    ) -> Option<Vec<(NodePath, Arc<mesh_core_elements::TemplateBindings>)>> {
        let paths = &list.items[index];
        let first = node_at_path(tree, paths.first()?)?.template_bindings()?;
        let origin = first
            .locals
            .as_deref()
            .and_then(outermost_origin)?;
        let rebind = mesh_core_frontend::rebind_nested_keyed_item(
            &list.list,
            state,
            &list.instance,
            Some(self as &dyn mesh_core_frontend::FrontendCompositionResolver),
            origin,
            &list.values[index],
            first
                .keyed_item
                .as_ref()
                .and_then(|item| item.inner_iterations.as_ref()),
            value,
        )?;
        let (locals, iterations) = match rebind {
            mesh_core_frontend::NestedItemRebind::Unchanged => return Some(Vec::new()),
            mesh_core_frontend::NestedItemRebind::Rebound(locals, iterations) => {
                (locals, iterations)
            }
        };
        let mut rebound = Vec::with_capacity(paths.len());
        let mut iteration = Vec::new();
        for path in paths {
            let bindings = node_at_path(tree, path)?.template_bindings()?;
            iteration.clear();
            iteration.extend(
                std::iter::successors(bindings.locals.as_deref(), |layer| {
                    layer.outer().map(Arc::as_ref)
                })
                .map(mesh_core_elements::TemplateLocals::origin),
            );
            // Innermost first; the item's own layer is the last.
            iteration.pop()?;
            let key: Vec<_> = iteration.iter().rev().copied().collect::<Option<_>>()?;
            let mut next = (**bindings).clone();
            next.locals = Some(Arc::clone(locals.get(&key)?));
            if let Some(item) = &mut next.keyed_item {
                item.inner_iterations = iterations.clone();
            }
            rebound.push((path.clone(), Arc::new(next)));
        }
        Some(rebound)
    }

    /// Write `recipe`'s new prop values into the live runtime of the local
    /// child `instance` and re-evaluate, without building its subtree, the
    /// child bindings that read what changed. `previous` is the recipe the
    /// child was last built from. Returns the patched nodes, or `None` when
    /// the change needs the child subtree refresh: a prop read by structure
    /// (`{#if}`, loops, nested component props), a changed prop-bound
    /// handler call, or a child that is not a live local component.
    fn patch_child_props(
        &self,
        tree: &WidgetNode,
        instance: &str,
        previous: &super::composition::ComponentPropRecipe,
        recipe: &super::composition::ComponentPropRecipe,
        evaluated_expressions: &mut HashSet<(String, String)>,
    ) -> Option<Vec<(NodePath, WidgetNode, mesh_core_elements::ChangeClass, bool)>> {
        // Prop-bound handler calls are wired onto the child's nodes when it
        // is built, keyed by the values of their props.
        let handlers_unchanged = recipe.handlers.keys().all(|name| {
            previous.props.values.get_by_name(name.as_str())
                == recipe.props.values.get_by_name(name.as_str())
        });
        if !handlers_unchanged || !self.refresh_local_component_props(instance, recipe) {
            return None;
        }
        let (expressions, module_id) = {
            let runtimes = self.runtimes.lock().unwrap();
            let runtime = runtimes.get(instance)?;
            if !runtime.script_ctx.dirty_state_affects_template() {
                return Some(Vec::new());
            }
            let (expressions, _) = runtime.script_ctx.template_expressions_reading_changes()?;
            if expressions.iter().any(|source| {
                runtime
                    .unpatchable_template_expressions
                    .contains(source.trim())
            }) {
                return None;
            }
            (expressions, runtime.module_id.clone())
        };
        let index = &self.template_binding_index;
        let mut paths = Vec::new();
        for expression in &expressions {
            let structural = index
                .list_readers
                .get(instance)
                .is_some_and(|readers| readers.contains_key(expression))
                || index
                    .component_readers
                    .get(instance)
                    .is_some_and(|readers| readers.contains_key(expression.trim()));
            if structural {
                return None;
            }
            paths.extend(index.readers.get(instance)?.get(expression)?.iter().cloned());
        }
        paths.sort_unstable();
        paths.dedup();
        let state = self.runtime_state(instance)?;
        let bound = LocaleBoundState::with_localized_misses(
            &state,
            self.locale
                .module_translator(translator_module_id(&module_id)),
            self.localized_misses_handle(instance),
        );
        let mut patched = Vec::with_capacity(paths.len());
        for path in paths {
            let mut node = node_at_path(tree, &path)?.clone();
            if let Some(bindings) = node.template_bindings() {
                for expression in bindings.expressions() {
                    evaluated_expressions
                        .insert((instance.to_string(), expression.trim().to_owned()));
                }
            }
            let patch = mesh_core_frontend::patch_template_bindings(&mut node, &bound, Some(self));
            let change = if patch.changed() {
                patch.change
            } else {
                mesh_core_elements::ChangeClass::empty()
            };
            patched.push((path, node, change, patch.dependencies_changed));
        }
        self.runtimes
            .lock()
            .unwrap()
            .get_mut(instance)?
            .script_ctx
            .consume_template_changes();
        Some(patched)
    }
}

/// The loop iteration that bound the outermost layer of `locals`.
fn outermost_origin(
    locals: &mesh_core_elements::TemplateLocals,
) -> Option<mesh_core_elements::LoopOrigin> {
    std::iter::successors(Some(locals), |layer| layer.outer().map(Arc::as_ref))
        .last()?
        .origin()
}

fn translator_module_id(module_id: &str) -> &str {
    module_id
        .split_once("::")
        .map_or(module_id, |(package, _)| package)
}

fn node_at_path<'tree>(root: &'tree WidgetNode, path: &[usize]) -> Option<&'tree WidgetNode> {
    let mut node = root;
    for &index in path {
        node = node.children.get(index)?;
    }
    Some(node)
}

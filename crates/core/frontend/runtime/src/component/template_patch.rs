//! Write-time template updates.
//!
//! When script writes change only public members that are read by recorded
//! element bindings, the bound properties are re-evaluated and written into
//! the retained tree in place. The template is not rebuilt and the retained
//! tree is not diffed; the patched nodes go through the targeted restyle.
//! Recorded child props flow through mounted components in tree order.
//! Uncovered structural reads queue a child-subtree refresh at paint, keeping
//! the last painted geometry during input. A child holding
//! slot content is only patched in place; when that is not enough, the frame
//! rebuilds, because the content is built with the parent's template.
//! Any member read by something a binding does not cover (a `{#if}`
//! condition, a structural loop change, or an unkeyed loop
//! body) leaves the frame on the narrow rebuild path.

use super::*;
use mesh_core_elements::Prop;
use mesh_core_scripting::LocaleBoundState;
use std::collections::{BTreeMap, BTreeSet};

/// A node to patch, addressed by its child-index path from the root.
type NodePath = Vec<usize>;

#[derive(Default)]
struct ChildPropPatch {
    nodes: Vec<(NodePath, WidgetNode, mesh_core_elements::ChangeClass, bool)>,
    forwarded: Vec<usize>,
}

#[derive(Default)]
pub(super) struct TemplateBindingIndex {
    readers: HashMap<Arc<str>, HashMap<String, Vec<NodePath>>>,
    list_readers: HashMap<Arc<str>, HashMap<String, Vec<usize>>>,
    lists: Vec<IndexedTemplateList>,
    components: Vec<(NodePath, super::composition::ComponentPropRecipe)>,
    component_readers: HashMap<String, HashMap<String, Vec<usize>>>,
    script_css_paths: HashMap<String, NodePath>,
}

struct IndexedTemplateList {
    instance: Arc<str>,
    list: Arc<mesh_core_elements::KeyedTemplateList>,
    items: Vec<Vec<NodePath>>,
    values: Vec<serde_json::Value>,
}

impl TemplateBindingIndex {
    /// Only instances that assign props from script need a second route to
    /// their wrapper. Static imports have no parent binding recipe.
    fn script_css_wrapper(
        &mut self,
        tree: &WidgetNode,
        instance: &str,
    ) -> Option<(NodePath, WidgetNode)> {
        fn find(node: &WidgetNode, instance: &str, path: &mut NodePath) -> bool {
            mesh_core_elements::frame_work::visit(
                mesh_core_elements::frame_work::Pass::BindingTargetDiscovery,
            );
            if node.memo_instance() == Some(instance) {
                return true;
            }
            for (index, child) in node.children.iter().enumerate() {
                path.push(index);
                if find(child, instance, path) {
                    return true;
                }
                path.pop();
            }
            false
        }

        let path = if let Some(path) = self.script_css_paths.get(instance) {
            path.clone()
        } else {
            let mut path = Vec::new();
            if !find(tree, instance, &mut path) {
                return None;
            }
            self.script_css_paths
                .insert(instance.to_owned(), path.clone());
            path
        };
        let wrapper = node_at_path(tree, &path)?;
        (wrapper.memo_instance() == Some(instance)).then(|| (path, wrapper.clone()))
    }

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
        let mut root_css_changed = false;
        let mut wrapper_styles = Vec::new();
        {
            let runtimes = self.runtimes.lock().unwrap();
            for instance_key in instance_keys {
                let Some(runtime) = runtimes.get(instance_key.as_str()) else {
                    return false;
                };
                if !runtime.dirty_state_affects_rendering() {
                    continue;
                }
                let Some((expressions, members)) =
                    runtime.script_ctx.template_expressions_reading_changes()
                else {
                    return false;
                };
                if !runtime.prop_definitions.is_empty()
                    && members.iter().any(|name| name == "props")
                    && mesh_core_frontend::FrontendCompositionResolver::projects_instance_css_props(
                        self,
                    )
                {
                    if instance_key == self.root_instance_key() {
                        root_css_changed = true;
                    } else {
                        let Some((path, mut wrapper)) = self
                            .template_binding_index
                            .script_css_wrapper(tree, instance_key)
                        else {
                            return false;
                        };
                        let Some(changed) = mesh_core_frontend::refresh_instance_css_props(
                            &mut wrapper,
                            &runtime.prop_definitions,
                            runtime.script_ctx.state(),
                        ) else {
                            return false;
                        };
                        if changed {
                            wrapper_styles.push((path, wrapper));
                        }
                    }
                }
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
        // The index is built in pre-order. Processing each target once in
        // that order settles all its parents before evaluating its inputs.
        let mut component_targets = BTreeSet::new();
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
                let expected = self
                    .runtimes
                    .lock()
                    .unwrap()
                    .get(instance.as_str())
                    .and_then(|runtime| {
                        runtime
                            .structural_readers
                            .get(expression.trim())
                            .copied()
                    })
                    .unwrap_or_default();
                // Empty, windowed and inner loops do not necessarily have
                // indexed rows. A sibling binding can read the same source.
                if expected.components != components.map_or(0, Vec::len)
                    || expected.lists != lists.map_or(0, Vec::len)
                {
                    return false;
                }
                if bindings.is_none() && lists.is_none() && components.is_none() {
                    return false;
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
        for list_index in list_targets {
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
            let Some(changed_items) = changed_items else {
                return false;
            };
            let mut changes = Vec::new();
            for (index, value) in changed_items {
                if list.values[index] == value {
                    continue;
                }
                if list.list.nested {
                    let Some(locals) = self.rebind_nested_item(tree, list, index, &bound, &value)
                    else {
                        return false;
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
        let mut tree = self.last_tree.take().expect("checked above");
        let mut staged: BTreeMap<NodePath, WidgetNode> = BTreeMap::new();
        let mut states: HashMap<String, Arc<mesh_core_scripting::ScriptState>> = HashMap::new();
        let mut patched = HashSet::new();
        let mut changes = mesh_core_elements::FrameDirty::default();
        for (path, wrapper) in wrapper_styles {
            patched.insert(wrapper.id);
            changes.mark(wrapper.id, Prop::Style.change_class());
            staged.insert(path, wrapper);
        }
        let mut dependencies_changed = false;
        let mut evaluated_expressions: HashSet<(String, String)> = HashSet::new();
        let mut replaced_paths: Vec<NodePath> = Vec::new();
        let mut refreshed_recipes = Vec::new();
        while let Some(target) = component_targets.pop_first() {
            let (path, mut recipe) = self.template_binding_index.components[target].clone();
            // A replaced ancestor rebuilds all nested references using the
            // refreshed runtime state. Do not publish an old descendant over it.
            if replaced_paths
                .iter()
                .any(|ancestor| path.starts_with(ancestor))
            {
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
            let previous = &self.template_binding_index.components[target].1;
            // Expressions that call functions are re-evaluated on every write;
            // most of them, such as translations, yield the same props.
            if recipe.props.values == previous.props.values {
                continue;
            }
            let Some(node) = node_at_path(&tree, &path) else {
                continue;
            };
            let Some(instance) = node.memo_instance().map(Arc::<str>::from) else {
                self.last_tree = Some(tree);
                return false;
            };
            let refresh_queued = self
                .pending_component_prop_refreshes
                .iter()
                .any(|(queued, _)| path.starts_with(queued));
            if !refresh_queued
                && let Some(child_patches) = self.patch_child_props(
                    &tree,
                    &instance,
                    target,
                    &recipe,
                    &mut evaluated_expressions,
                )
            {
                component_targets.extend(child_patches.forwarded);
                for (child_path, child, change, child_dependencies_changed) in child_patches.nodes {
                    dependencies_changed |= child_dependencies_changed;
                    if !change.is_empty() {
                        patched.insert(child.id);
                        changes.mark(child.id, change);
                    }
                    staged.insert(child_path, child);
                }
                refreshed_recipes.push((target, instance, recipe));
                continue;
            }
            // Slot content is built only with the parent's template.
            if recipe.projected {
                self.last_tree = Some(tree);
                return false;
            }
            patched.insert(node.id);
            changes.mark(
                node.id,
                mesh_core_elements::ChangeClass::LAYOUT
                    | mesh_core_elements::ChangeClass::PAINT
                    | mesh_core_elements::ChangeClass::HIT
                    | mesh_core_elements::ChangeClass::A11Y,
            );
            self.pending_component_prop_refreshes
                .retain(|(target, _)| !target.starts_with(&path));
            if !self
                .pending_component_prop_refreshes
                .iter()
                .any(|(ancestor, _)| path.starts_with(ancestor))
            {
                self.pending_component_prop_refreshes
                    .push((path.clone(), recipe.clone()));
            }
            refreshed_recipes.push((target, instance, recipe));
            replaced_paths.push(path);
        }
        targets.retain(|path| {
            !replaced_paths
                .iter()
                .any(|ancestor| path.starts_with(ancestor))
        });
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
            // Supersedes a child-prop patch of the same node: every binding was
            // re-evaluated after the props were written.
            staged.insert(path.clone(), node);
        }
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
        for (target, instance, recipe) in refreshed_recipes {
            self.component_prop_recipes
                .get_mut()
                .insert(instance, recipe.clone());
            self.template_binding_index.components[target].1 = recipe;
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

        if root_css_changed {
            // Root props can affect any descendant, including rules with
            // no template bindings or state selectors.
            self.interaction_snapshot_valid = false;
            self.invalidate_style_path(ComponentDirtyFlags::STYLE_RELAYOUT);
        }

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
    /// Bindings of a changed item of a nested keyed list, each node's locals
    /// rebound from `value`. `None` when an inner loop's keys changed, so
    /// the item's shape needs a rebuild.
    fn rebind_nested_item(
        &self,
        tree: &WidgetNode,
        list: &IndexedTemplateList,
        index: usize,
        state: &dyn mesh_core_elements::VariableStore,
        value: &serde_json::Value,
    ) -> Option<Vec<(NodePath, Arc<mesh_core_elements::TemplateBindings>)>> {
        let paths = &list.items[index];
        let origin = node_at_path(tree, paths.first()?)?
            .template_bindings()?
            .locals
            .as_deref()
            .and_then(|locals| {
                std::iter::successors(Some(locals), |layer| layer.outer().map(Arc::as_ref))
                    .last()?
                    .origin()
            })?;
        let locals = mesh_core_frontend::rebind_nested_keyed_item(
            &list.list,
            state,
            &list.instance,
            Some(self as &dyn mesh_core_frontend::FrontendCompositionResolver),
            origin,
            &list.values[index],
            value,
        )?;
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
            rebound.push((path.clone(), Arc::new(next)));
        }
        Some(rebound)
    }

    /// Return the element patches and descendant prop readers affected by
    /// this publication. Missing coverage, structural changes and rewired
    /// callbacks require a subtree refresh instead.
    fn patch_child_props(
        &self,
        tree: &WidgetNode,
        instance: &str,
        target: usize,
        recipe: &super::composition::ComponentPropRecipe,
        evaluated_expressions: &mut HashSet<(String, String)>,
    ) -> Option<ChildPropPatch> {
        let index = &self.template_binding_index;
        let (wrapper_path, previous) = &index.components[target];
        // Prop-bound handler calls are wired onto the child's nodes when it
        // is built, keyed by the values of their props.
        let handlers_unchanged = recipe.handlers.keys().all(|name| {
            previous.props.values.get_by_name(name.as_str())
                == recipe.props.values.get_by_name(name.as_str())
        });
        if !handlers_unchanged {
            return None;
        }
        let component = self.refresh_component_props(instance, recipe)?;
        let mut result = ChildPropPatch::default();
        let mut paths = Vec::new();
        let module_id = {
            let runtimes = self.runtimes.lock().unwrap();
            let runtime = runtimes.get(instance)?;
            if runtime.script_ctx.dirty_state_affects_template() {
                let (expressions, _) = runtime.script_ctx.template_expressions_reading_changes()?;
                for expression in expressions {
                    let source = expression.trim();
                    let expected = runtime
                        .structural_readers
                        .get(source)
                        .copied()
                        .unwrap_or_default();
                    let components = index
                        .component_readers
                        .get(instance)
                        .and_then(|r| r.get(source));
                    let nodes = index.readers.get(instance).and_then(|r| r.get(&expression));
                    if runtime.unpatchable_template_expressions.contains(source)
                        || expected.lists != 0
                        || expected.components != components.map_or(0, Vec::len)
                        || (nodes.is_none() && components.is_none())
                    {
                        return None;
                    }
                    if let Some(components) = components {
                        for &child in components {
                            if child <= target
                                || !index.components[child].0.starts_with(wrapper_path)
                            {
                                return None;
                            }
                            result.forwarded.push(child);
                        }
                    }
                    if let Some(nodes) = nodes {
                        paths.extend(nodes.iter().cloned());
                    }
                }
            }
            runtime.module_id.clone()
        };
        paths.sort_unstable();
        paths.dedup();
        let state = self.runtime_state(instance)?;
        let bound = LocaleBoundState::with_localized_misses(
            &state,
            self.locale
                .module_translator(translator_module_id(&module_id)),
            self.localized_misses_handle(instance),
        );
        if let Some(props) = component.props.as_ref()
            && mesh_core_frontend::FrontendCompositionResolver::projects_instance_css_props(self)
        {
            let mut wrapper = node_at_path(tree, wrapper_path)?.clone();
            if mesh_core_frontend::refresh_instance_css_props(&mut wrapper, &props.props, &bound)? {
                result.nodes.push((
                    wrapper_path.clone(),
                    wrapper,
                    Prop::Style.change_class(),
                    false,
                ));
            }
        }
        result.nodes.reserve(paths.len());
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
            result
                .nodes
                .push((path, node, change, patch.dependencies_changed));
        }
        self.runtimes
            .lock()
            .unwrap()
            .get_mut(instance)?
            .script_ctx
            .consume_template_changes();
        Some(result)
    }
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

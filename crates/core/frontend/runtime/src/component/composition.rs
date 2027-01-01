use mesh_core_elements::Prop;
use std::collections::{BTreeMap, HashMap};

use mesh_core_elements::style::Dimension;
use mesh_core_elements::{AttributeMap, ComponentCompositionProps, EventHandlerCall, WidgetNode};
use mesh_core_frontend::FrontendCompositionResolver;
use mesh_core_interaction::source_element_tag;
use mesh_core_module::ModuleType;

use super::{FrontendSurfaceComponent, memo};

#[derive(Clone)]
pub(super) struct ComponentPropRecipe {
    pub host: mesh_core_module::Manifest,
    pub parent: String,
    pub owner: Option<std::path::PathBuf>,
    pub alias: String,
    pub ordinal: usize,
    pub duplicate: Option<usize>,
    pub props: ComponentCompositionProps,
    pub handlers: BTreeMap<String, EventHandlerCall>,
    pub container: (f32, f32),
    /// The child holds slot content, which is built only with the parent's
    /// template, so the child cannot be refreshed on its own.
    pub projected: bool,
}

impl FrontendSurfaceComponent {
    /// The local component `alias` names inside `host` (or inside the
    /// contribution that owns `owner_source_path`), with the module that
    /// compiled it.
    fn local_component(
        &self,
        host: &mesh_core_module::Manifest,
        owner_source_path: Option<&std::path::Path>,
        alias: &str,
    ) -> Option<(
        &mesh_core_frontend::CompiledFrontendModule,
        mesh_core_frontend::ResolvedLocalComponent,
    )> {
        let primary_compiled = self
            .frontend_catalog
            .modules
            .get(&host.package.id)
            .map(|entry| &entry.compiled);
        // A contribution root carries its own local components. Resolve the
        // owner first, then resolve the alias inside that owner's namespace;
        // another recursive owner using the same alias must not participate.
        let local_compiled = if let Some(owner) = owner_source_path {
            primary_compiled
                .filter(|compiled| compiled.owns_component_path(owner))
                .or_else(|| {
                    self.frontend_catalog
                        .contribution_entries_for(&host.package.id)
                        .find(|compiled| compiled.owns_component_path(owner))
                })
        } else {
            primary_compiled
                .filter(|compiled| compiled.has_local_component(None, alias))
                .or_else(|| {
                    self.frontend_catalog
                        .contribution_entries_for(&host.package.id)
                        .find(|compiled| compiled.has_local_component(None, alias))
                })
                .or(primary_compiled)
        }?;
        let resolved = local_compiled.local_component_for(owner_source_path, alias)?;
        Some((local_compiled, resolved))
    }

    /// The named component export `alias` imports, with the exporting
    /// module's compilation. `None` when `alias` does not import one.
    fn exported_component(
        &self,
        host: &mesh_core_module::Manifest,
        owner_source_path: Option<&std::path::Path>,
        alias: &str,
    ) -> Option<
        Result<
            (
                &mesh_core_frontend::CompiledFrontendModule,
                mesh_core_frontend::ResolvedLocalComponent,
            ),
            String,
        >,
    > {
        let export = self
            .frontend_catalog
            .imported_component_export(host, owner_source_path, alias)?;
        let module_id =
            match self
                .frontend_catalog
                .imported_component_module_id(host, owner_source_path, alias)
            {
                Ok(module_id) => module_id,
                Err(message) => return Some(Err(message)),
            };
        let Some(entry) = self.frontend_catalog.modules.get(&module_id) else {
            return Some(Err(format!("missing embedded module '{module_id}'")));
        };
        Some(
            entry
                .compiled
                .component_export(&export)
                .map(|resolved| (&*entry.compiled, resolved))
                .ok_or_else(|| {
                    format!("module '{module_id}' exports no component named '{export}'")
                }),
        )
    }

    /// Publish the same resolved inputs as a child build. Only already
    /// mounted components qualify. Surface portals still require a build.
    pub(super) fn refresh_component_props(
        &self,
        instance_key: &str,
        recipe: &ComponentPropRecipe,
    ) -> Option<std::sync::Arc<mesh_core_component::ComponentFile>> {
        if !self.runtimes.lock().unwrap().contains_key(instance_key) {
            return None;
        }
        let host = &recipe.host;
        let owner = recipe.owner.as_deref();
        let alias = &recipe.alias;
        let file = match self.local_component(host, owner, alias) {
            Some(file) => Some(file),
            None => self.exported_component(host, owner, alias).transpose().ok()?,
        };
        if let Some((compiled, resolved)) = file {
            let props_json = self.props_for_import(
                &host.package.id,
                &compiled.manifest.package.id,
                &recipe.props,
                &resolved.component,
            );
            self.ensure_local_component_runtime(
                instance_key,
                &compiled.manifest.package.id,
                &compiled.manifest,
                alias,
                &resolved.component,
                &resolved.source_path,
                &props_json,
            )
            .ok()?;
            return Some(resolved.component);
        }
        let module_id = self.frontend_catalog.imported_component_module_id(host, owner, alias).ok()?;
        let compiled = &self.frontend_catalog.modules.get(&module_id)?.compiled;
        if compiled.manifest.package.module_type == ModuleType::Surface {
            return None;
        }
        let props_json = self.props_for_import(
            &host.package.id,
            &module_id,
            &recipe.props,
            &compiled.component,
        );
        self.ensure_runtime_for_compiled(instance_key, compiled, &props_json).ok()?;
        Some(std::sync::Arc::clone(&compiled.component))
    }

    fn props_for_import(
        &self,
        host_id: &str,
        child_id: &str,
        props: &ComponentCompositionProps,
        component: &mesh_core_component::ComponentFile,
    ) -> HashMap<String, serde_json::Value> {
        let mut values = normalized_runtime_props_json(props, component);
        if host_id != child_id {
            qualify_authored_module_tokens(&self.active_theme.borrow(), host_id, &mut values);
        }
        values
    }

    fn record_filled_slots(&self, instance_key: &std::sync::Arc<str>, props: &ComponentCompositionProps) {
        let mut slots = self.component_slots.borrow_mut();
        if props.slots.is_empty() {
            if !slots.is_empty() {
                slots.remove(instance_key);
            }
        } else if slots.get(instance_key) != Some(&props.slots) {
            slots.insert(std::sync::Arc::clone(instance_key), props.slots.clone());
        }
    }

    fn record_component_instance_build(
        &self,
        instance_key: &str,
        module_id: &str,
        started: Option<std::time::Instant>,
    ) {
        let Some(started) = started else {
            return;
        };
        mesh_core_debug::allocation::with_tracking_suspended(|| {
            self.profiling_records.borrow_mut().push(
                mesh_core_frontend_shell_adapter::ComponentProfilingRecord {
                    stage: mesh_core_debug::ProfilingStage::TreeBuild,
                    duration: started.elapsed(),
                    module_id: Some(module_id.to_owned()),
                    trigger_kind: Some(format!("attribution:component_instance:{instance_key}")),
                },
            );
        });
    }

    fn record_avoided_component_build(&self) {
        if !self.profiling_enabled {
            return;
        }
        mesh_core_debug::allocation::with_tracking_suspended(|| {
            self.profiling_records.borrow_mut().push(
                mesh_core_frontend_shell_adapter::ComponentProfilingRecord {
                    stage: mesh_core_debug::ProfilingStage::TreeBuild,
                    duration: std::time::Duration::ZERO,
                    module_id: Some(self.compiled.manifest.package.id.clone()),
                    trigger_kind: Some("waste:component_build_avoided".to_owned()),
                },
            );
        });
    }

    fn next_loop_occurrence(
        &self,
        host_instance_key: &str,
        source_ordinal: usize,
        repeated_by_loop: bool,
        loop_identity: Option<&str>,
    ) -> Option<usize> {
        if !repeated_by_loop {
            return None;
        }
        let host_instance_key = self.instance_keys.borrow_mut().intern(host_instance_key);
        let loop_identity = loop_identity.map(std::sync::Arc::from);
        let mut occurrences = self.composition_occurrences.borrow_mut();
        let next = occurrences
            .entry((host_instance_key, source_ordinal, loop_identity))
            .or_default();
        let ordinal = *next;
        *next += 1;
        Some(ordinal)
    }
}

impl FrontendCompositionResolver for FrontendSurfaceComponent {
    fn projects_instance_css_props(&self) -> bool {
        self.cached_restyle_rules.is_none() || self.cached_restyle_uses_css_props
    }

    fn bind_handler_expression(
        &self,
        instance_key: &str,
        expression: &mesh_core_expression::CompiledExpression,
        locals: &serde_json::Map<String, serde_json::Value>,
        source: &str,
        call_binding: bool,
    ) -> Option<mesh_core_elements::HandlerTarget> {
        let runtimes = self.runtimes.lock().ok()?;
        let runtime = runtimes.get(instance_key)?;
        match runtime
            .script_ctx
            .bind_event_expression(expression, locals, source, call_binding)
        {
            Ok(target) => target,
            Err(error) => {
                self.record_template_expression_failure(instance_key, source, error);
                None
            }
        }
    }

    fn evaluate_template_expression(
        &self,
        instance_key: &str,
        expression: &mesh_core_expression::CompiledExpression,
        locals: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<mesh_core_frontend::TemplateExpressionResult> {
        if let Some(value) = local_style_binding(expression, |name| locals.get(name)) {
            return Some(mesh_core_frontend::TemplateExpressionResult {
                value,
                service_reads: Vec::new(),
                failed: false,
            });
        }
        let runtimes = self.runtimes.lock().ok()?;
        let runtime = runtimes.get(instance_key)?;
        match runtime
            .script_ctx
            .evaluate_compiled_template_expression(expression, locals)
        {
            Ok((value, service_reads)) => {
                Some(mesh_core_frontend::TemplateExpressionResult {
                    value,
                    service_reads,
                    failed: false,
                })
            }
            Err(error) => {
                self.record_template_expression_failure(instance_key, expression.source(), error);
                Some(mesh_core_frontend::TemplateExpressionResult {
                    value: serde_json::Value::Null,
                    service_reads: Vec::new(),
                    failed: true,
                })
            }
        }
    }
    fn evaluate_template_expression_in(
        &self,
        instance_key: &str,
        expression: &mesh_core_expression::CompiledExpression,
        locals: Option<&std::sync::Arc<mesh_core_elements::TemplateLocals>>,
    ) -> Option<mesh_core_frontend::TemplateExpressionResult> {
        if let Some(value) = local_style_binding(expression, |name| locals?.get(name)) {
            return Some(mesh_core_frontend::TemplateExpressionResult {
                value,
                service_reads: Vec::new(),
                failed: false,
            });
        }
        let runtimes = self.runtimes.lock().ok()?;
        let runtime = runtimes.get(instance_key)?;
        match runtime
            .script_ctx
            .evaluate_compiled_template_expression_in(expression, locals)
        {
            Ok((value, service_reads)) => {
                Some(mesh_core_frontend::TemplateExpressionResult {
                    value,
                    service_reads,
                    failed: false,
                })
            }
            Err(error) => {
                self.record_template_expression_failure(instance_key, expression.source(), error);
                Some(mesh_core_frontend::TemplateExpressionResult {
                    value: serde_json::Value::Null,
                    service_reads: Vec::new(),
                    failed: true,
                })
            }
        }
    }


    fn evaluate_template_iterable(
        &self,
        instance_key: &str,
        expression: &mesh_core_expression::CompiledExpression,
        locals: Option<&std::sync::Arc<mesh_core_elements::TemplateLocals>>,
    ) -> Option<mesh_core_frontend::TemplateExpressionResult<std::sync::Arc<serde_json::Value>>> {
        let runtimes = self.runtimes.lock().ok()?;
        let runtime = runtimes.get(instance_key)?;
        match runtime.script_ctx.evaluate_template_iterable(expression, locals) {
            Ok((value, service_reads)) => Some(mesh_core_frontend::TemplateExpressionResult {
                value,
                service_reads,
                failed: false,
            }),
            Err(error) => {
                self.record_template_expression_failure(instance_key, expression.source(), error);
                None
            }
        }
    }

    fn render_import(
        &self,
        host: &mesh_core_module::Manifest,
        host_instance_key: &str,
        owner_source_path: Option<&std::path::Path>,
        alias: &str,
        source_ordinal: usize,
        duplicate_ordinal: Option<usize>,
        repeated_by_loop: bool,
        loop_identity: Option<&str>,
        props: &ComponentCompositionProps,
        prop_handler_calls: &BTreeMap<String, EventHandlerCall>,
        projection: Option<&dyn mesh_core_frontend::ProjectedContent>,
        container_width: f32,
        container_height: f32,
    ) -> Option<WidgetNode> {
        let recipe = (!repeated_by_loop && !props.bindings.is_empty())
            .then(|| ComponentPropRecipe {
                host: host.clone(),
                parent: host_instance_key.to_owned(),
                owner: owner_source_path.map(std::path::Path::to_path_buf),
                alias: alias.to_owned(),
                ordinal: source_ordinal,
                duplicate: duplicate_ordinal,
                props: props.clone(),
                handlers: prop_handler_calls.clone(),
                container: (container_width, container_height),
                projected: projection.is_some(),
            });
        let record_recipe = |node: &mut WidgetNode, instance: &std::sync::Arc<str>| {
            if !props.render_imports.is_empty() {
                node.set_render_imports(mesh_core_elements::RenderImportScope {
                    child: instance.clone(),
                    parent: host_instance_key.into(),
                    names: props.render_imports.clone(),
                });
            }
            if let Some(recipe) = &recipe {
                self.component_prop_recipes
                    .borrow_mut()
                    .insert(std::sync::Arc::clone(instance), recipe.clone());
                node.set_memo_instance(std::sync::Arc::clone(instance));
            } else {
                self.component_prop_recipes.borrow_mut().remove(instance);
            }
        };
        let projection_host = projection.map(|_| host_instance_key);
        let loop_ordinal = self.next_loop_occurrence(
            host_instance_key,
            source_ordinal,
            repeated_by_loop,
            loop_identity,
        );
        // A named component export is a component file of the exporting
        // module, so it is built the way that module's local components are,
        // with that module's identity.
        let file_component = match self.local_component(host, owner_source_path, alias) {
            Some((compiled, resolved)) => Some((compiled, resolved, "local")),
            None => match self.exported_component(host, owner_source_path, alias) {
                Some(Ok((compiled, resolved))) => Some((compiled, resolved, "import")),
                Some(Err(message)) => return Some(self.build_error_widget(container_height, &host.package.id, message)),
                None => None,
            },
        };
        if let Some((compiled, resolved, occurrence_kind)) = file_component {
            let instance_key = self.instance_keys.borrow_mut().intern_embedded_occurrence(
                host_instance_key,
                occurrence_kind,
                alias,
                duplicate_ordinal,
                loop_ordinal,
                loop_identity,
            );
            self.component_callbacks
                .borrow_mut()
                .insert(instance_key.clone(), props.callbacks.clone());
            self.record_filled_slots(&instance_key, props);
            let props_fingerprint = memo::component_props_fingerprint(props, prop_handler_calls);
            if let Some(mut node) = self.lookup_component_memo(
                &instance_key,
                props_fingerprint,
                memo::MemoPropsRef::Component(props, prop_handler_calls),
                projection_host,
                container_width,
                container_height,
            ) {
                self.record_avoided_component_build();
                record_recipe(&mut node, &instance_key);
                return Some(node);
            }
            if projection.is_some() {
                self.begin_projected_build(&instance_key);
            }
            let marks_before = self.begin_component_memo_build(
                &compiled.manifest.package.id,
                projection.is_some(),
            );
            let build_started = self.profiling_enabled.then(std::time::Instant::now);
            let bind_this = props.bind_this.clone();
            let props_json = self.props_for_import(
                &host.package.id,
                &compiled.manifest.package.id,
                props,
                &resolved.component,
            );
            let mut node = self.render_local_component(
                &compiled.manifest,
                alias,
                &resolved.component,
                &resolved.source_path,
                &instance_key,
                &props_json,
                container_width,
                container_height,
                // A local component takes its module root's rules; an export
                // is a root of its own.
                (occurrence_kind == "local")
                    .then(|| compiled.component.style.as_ref())
                    .flatten()
                    .map(|style| style.rules.as_slice())
                    .unwrap_or(&[]),
                projection,
            );
            if embedded_root_is_popover(&node) {
                self.has_promoted_popover_wrappers.set(true);
                self.popover_wrapper_marks
                    .set(self.popover_wrapper_marks.get().wrapping_add(1));
                node.attributes.insert(Prop::Hidden, "true".into());
                node.mark_promoted_popover();
            }
            annotate_source_file(&mut node, &resolved.source_path.display().to_string());
            apply_prop_handler_calls(&mut node, &props.values, prop_handler_calls);
            if let Some(binding) = bind_this.and_then(|value| simple_state_binding(&value)) {
                self.bind_child_instance(host_instance_key, &binding, &instance_key);
            }
            if self.known_runtime_creation_failure(&instance_key).is_none() {
                self.store_component_memo(
                    &instance_key,
                    props_fingerprint,
                    memo::MemoPropsRef::Component(props, prop_handler_calls),
                    projection_host,
                    container_width,
                    container_height,
                    marks_before,
                    &mut node,
                );
            }
            self.record_component_instance_build(
                &instance_key,
                &compiled.manifest.package.id,
                build_started,
            );
            record_recipe(&mut node, &instance_key);
            return Some(node);
        }

        let module_id =
            match self
                .frontend_catalog
                .imported_component_module_id(host, owner_source_path, alias)
            {
                Ok(id) => id,
                Err(message) => return Some(self.build_error_widget(container_height, &host.package.id, message)),
            };

        // Surface modules are portals: their visibility is tracked via pending_surface_states
        // and translated to ShowSurface/HideSurface requests in tick(). They render nothing inline.
        let is_surface = self
            .frontend_catalog
            .modules
            .get(&module_id)
            .map(|e| e.compiled.manifest.package.module_type == ModuleType::Surface)
            .unwrap_or(false);
        if is_surface {
            let hidden = props
                .values
                .get(Prop::Hidden)
                .map(|v| v == "true" || v == "True")
                .unwrap_or(false);
            if let Some(binding) = props
                .bindings
                .get(Prop::Hidden)
                .and_then(|binding| simple_state_binding(binding))
            {
                self.portal_hidden_bindings.borrow_mut().insert(
                    module_id.clone(),
                    (
                        self.instance_keys.borrow_mut().intern(host_instance_key),
                        binding,
                    ),
                );
            }
            self.pending_surface_states
                .borrow_mut()
                .insert(module_id, !hidden);
            // Portal visibility must be re-published on every build; an
            // enclosing subtree containing this write is not memoizable.
            self.portal_state_writes
                .set(self.portal_state_writes.get().wrapping_add(1));
            let mut placeholder = WidgetNode::new("box");
            placeholder.computed_style.width = Dimension::Px(0.0);
            placeholder.computed_style.height = Dimension::Px(0.0);
            placeholder.attributes.insert(Prop::Hidden, "true".into());
            return Some(placeholder);
        }

        let Some(entry) = self.frontend_catalog.modules.get(&module_id) else {
            return Some(self.build_error_widget(container_height, 
                &module_id,
                format!("missing embedded module '{module_id}'"),
            ));
        };

        let instance_key = self.instance_keys.borrow_mut().intern_embedded_occurrence(
            host_instance_key,
            "import",
            alias,
            duplicate_ordinal,
            loop_ordinal,
            loop_identity,
        );
        self.component_callbacks
            .borrow_mut()
            .insert(instance_key.clone(), props.callbacks.clone());
        self.record_filled_slots(&instance_key, props);
        let props_fingerprint = memo::component_props_fingerprint(props, prop_handler_calls);
        if let Some(mut node) = self.lookup_component_memo(
            &instance_key,
            props_fingerprint,
            memo::MemoPropsRef::Component(props, prop_handler_calls),
            projection_host,
            container_width,
            container_height,
        ) {
            self.record_avoided_component_build();
            record_recipe(&mut node, &instance_key);
            return Some(node);
        }
        if projection.is_some() {
            self.begin_projected_build(&instance_key);
        }
        let marks_before = self.begin_component_memo_build(&module_id, projection.is_some());
        let build_started = self.profiling_enabled.then(std::time::Instant::now);
        let props_json = self.props_for_import(
            &host.package.id,
            &module_id,
            props,
            &entry.compiled.component,
        );
        let bind_this = props.bind_this.clone();
        let mut node = self.render_embedded_instance(
            &instance_key,
            &module_id,
            &props_json,
            container_width,
            container_height,
            projection,
        );
        apply_prop_handler_calls(&mut node, &props.values, prop_handler_calls);
        if let Some(binding) = bind_this.and_then(|value| simple_state_binding(&value)) {
            self.bind_child_instance(host_instance_key, &binding, &instance_key);
        }
        // Inline component modules whose root element is a `<popover>` are never
        // painted inline: the popover is realized as a promoted child `xdg_popup`
        // surface. Mark the embedded wrapper as hidden (so it is skipped by parent
        // painting and hit-testing) and tag it for out-of-flow collapse. The actual
        // `position: absolute` geometry is applied in `finalize_tree` AFTER the
        // restyle pass, because restyle re-resolves `computed_style` purely from CSS
        // and would otherwise wipe any geometry set here. Taking the wrapper out of
        // flow keeps its (full-size) popover subtree intact for
        // `collect_child_surface_requests()` and child-surface painting while
        // preventing it from contributing to the trigger row's layout — otherwise
        // the resting popover would widen the control cluster and overlap
        // neighbouring buttons. Open and closed popovers collapse identically so
        // toggling a hover popover never relayouts its trigger; only open popovers
        // are additionally promoted to a child surface.
        if embedded_root_is_popover(&node) {
            self.has_promoted_popover_wrappers.set(true);
            self.popover_wrapper_marks
                .set(self.popover_wrapper_marks.get().wrapping_add(1));
            node.attributes.insert(Prop::Hidden, "true".into());
            node.mark_promoted_popover();
        }
        if self.known_runtime_creation_failure(&instance_key).is_none() {
            self.store_component_memo(
                &instance_key,
                props_fingerprint,
                memo::MemoPropsRef::Component(props, prop_handler_calls),
                projection_host,
                container_width,
                container_height,
                marks_before,
                &mut node,
            );
        }
        self.record_component_instance_build(&instance_key, &module_id, build_started);
        record_recipe(&mut node, &instance_key);
        Some(node)
    }

    fn render_slot(
        &self,
        host: &mesh_core_module::Manifest,
        host_instance_key: &str,
        extension_point: Option<&str>,
        slot_name: Option<&str>,
        customizable: bool,
        container_width: f32,
        container_height: f32,
    ) -> Vec<WidgetNode> {
        let Some(extension_point) = extension_point else {
            return Vec::new();
        };
        // A host renders only points it declares. An undeclared `<slot>` is a
        // graph diagnostic, not a silently empty region.
        if !host.hosted_extension_points.contains_key(extension_point) {
            return Vec::new();
        }

        let contributions = self
            .frontend_catalog
            .extension_point_contributions_for(&host.package.id, extension_point);
        let selected = if customizable {
            let Some(slot_name) = slot_name else {
                return vec![self.build_error_widget(container_height, 
                    &host.package.id,
                    "customizable slot has no stable name",
                )];
            };
            let requested = self
                .frontend_catalog
                .node_slot_placement(host_instance_key, slot_name)
                .map(|slot| {
                    slot.nodes
                        .iter()
                        .map(|node| {
                            (
                                node.id.clone(),
                                node.contribution.clone(),
                                node.props.clone(),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|| {
                    host.hosted_extension_points
                        .get(extension_point)
                        .and_then(|hosted| hosted.slots.get(slot_name))
                        .map(|slot| {
                            slot.defaults
                                .iter()
                                .enumerate()
                                .map(|(index, reference)| {
                                    (
                                        format!("default-{index}"),
                                        reference.clone(),
                                        serde_json::Map::new(),
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                });
            let mut selected = Vec::with_capacity(requested.len());
            for (placement_id, reference, prop_overrides) in requested {
                let Some((source_module_id, contribution_id)) = reference.rsplit_once(':') else {
                    selected.push(Err(format!(
                        "slot '{slot_name}' has invalid contribution reference '{reference}'"
                    )));
                    continue;
                };
                let Some(contribution) = contributions.iter().find(|entry| {
                    entry.source_module_id == source_module_id
                        && entry.contribution_id == contribution_id
                }) else {
                    selected.push(Err(format!(
                        "slot '{slot_name}' cannot resolve contribution '{reference}'"
                    )));
                    continue;
                };
                let mut contribution = contribution.clone();
                contribution.props.extend(prop_overrides);
                contribution.props_fingerprint =
                    super::memo::slot_props_fingerprint(&contribution.props);
                selected.push(Ok((placement_id, contribution)));
            }
            selected
        } else {
            // A local id names the instance; when two modules contribute the
            // same id, the source module disambiguates so they never share a
            // runtime, memo or state. Unambiguous ids keep their stable key.
            let shared_id = |id: &str| {
                contributions
                    .iter()
                    .filter(|entry| entry.contribution_id == id)
                    .count()
                    > 1
            };
            contributions
                .iter()
                .cloned()
                .map(|contribution| {
                    let placement_id = if shared_id(&contribution.contribution_id) {
                        format!(
                            "{}:{}",
                            contribution.source_module_id, contribution.contribution_id
                        )
                    } else {
                        contribution.contribution_id.clone()
                    };
                    Ok((placement_id, contribution))
                })
                .collect()
        };

        // The host's declared maximum applies before any instance is built, so
        // excess contributions never initialize or mount.
        let mut selected = selected;
        if let Some(max) = host
            .hosted_extension_points
            .get(extension_point)
            .and_then(|hosted| hosted.max)
        {
            selected.truncate(max as usize);
        }

        let mut nodes = Vec::with_capacity(selected.len());
        for selected in selected {
            let (placement_id, contribution) = match selected {
                Ok(selected) => selected,
                Err(message) => {
                    nodes.push(self.build_error_widget(container_height, &host.package.id, message));
                    continue;
                }
            };
            let Some(compiled) = self.frontend_catalog.contribution_entry(
                &contribution.source_module_id,
                &contribution.contribution_id,
            ) else {
                nodes.push(self.build_error_widget(container_height, &contribution.source_module_id, format!(
                    "extension point '{extension_point}' has no compiled entry for '{}' from '{}'",
                    contribution.contribution_id, contribution.source_module_id
                )));
                continue;
            };

            let instance_key = self.instance_keys.borrow_mut().intern_slot(
                host_instance_key,
                slot_name.unwrap_or(extension_point),
                &placement_id,
            );
            let mut node = if let Some(node) = self.lookup_component_memo(
                &instance_key,
                contribution.props_fingerprint,
                super::memo::MemoPropsRef::Slot(&contribution.props),
                None,
                container_width,
                container_height,
            ) {
                self.record_avoided_component_build();
                node
            } else {
                let marks_before =
                    self.begin_component_memo_build(&compiled.manifest.package.id, false);
                let build_started = self.profiling_enabled.then(std::time::Instant::now);
                let props_json: HashMap<String, serde_json::Value> = contribution
                    .props
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
                let mut node = self.render_embedded_compiled_instance(
                    &instance_key,
                    &contribution.source_module_id,
                    compiled,
                    &props_json,
                    container_width,
                    container_height,
                    None,
                );
                self.store_component_memo(
                    &instance_key,
                    contribution.props_fingerprint,
                    super::memo::MemoPropsRef::Slot(&contribution.props),
                    None,
                    container_width,
                    container_height,
                    marks_before,
                    &mut node,
                );
                self.record_component_instance_build(
                    &instance_key,
                    &contribution.source_module_id,
                    build_started,
                );
                node
            };
            node.set_slot_source(contribution.source_module_id.as_str());
            nodes.push(node);
        }

        nodes
    }
}

pub(super) fn annotate_source_file(node: &mut WidgetNode, source_path: &str) {
    fn annotate(node: &mut WidgetNode, source_path: &std::sync::Arc<str>) {
        if node.source_file().is_none() {
            node.set_source_file(source_path.clone());
        }
        for child in &mut node.children {
            annotate(child, source_path);
        }
    }
    annotate(node, &std::sync::Arc::from(source_path));
}

/// Returns true when an embedded component's rendered tree has a `<popover>` as its
/// top-level content, regardless of open state. The root node from
/// `build_tree_with_state` is always a "surface" wrapper, so the actual element is the
/// first child. The popover element paints as a generic `box`, carrying its identity on
/// `data-mesh-element`, so match on `source_element_tag` rather than the raw render tag.
fn embedded_root_is_popover(node: &WidgetNode) -> bool {
    node.children
        .first()
        .is_some_and(|child| source_element_tag(child) == "popover" || child.is_promoted_popover())
}

fn runtime_props_json(props: &AttributeMap) -> HashMap<String, serde_json::Value> {
    let mut props_json = HashMap::with_capacity(props.len());
    for (key, value) in props.iter_values() {
        let value = value.to_json_value();
        // `<props>` configuration remains scalar and is validated separately.
        // Component composition also carries resolved runtime values, though,
        // including arrays/tables such as BubbleOptions' `items`. Dropping
        // those values here makes the child see its script default instead of
        // the parent's binding and silently removes the child subtree.
        props_json.insert(key.as_str().to_string(), value);
    }
    props_json
}

/// Normalize values at the component boundary before they enter the child
/// runtime. Static attributes arrive as strings even when the child declares a
/// number, boolean, or duration prop; dynamic bindings retain their JSON type
/// and must use the strict JSON conversion instead of receiving literal
/// syntax coercion.
/// A style binding made of literal text and `style:prop={item.field}`
/// directives whose paths start at template locals (loop items), evaluated
/// without the script runtime: such bindings read no component member. A
/// value the helper would not simply append (a number, a table, an error)
/// leaves it to the runtime.
fn local_style_binding<'a>(
    expression: &mesh_core_expression::CompiledExpression,
    local: impl Fn(&str) -> Option<&'a serde_json::Value>,
) -> Option<serde_json::Value> {
    use mesh_core_expression::StylePart;
    let parts = expression.style_parts()?;
    let mut style = String::new();
    for part in parts {
        match part {
            StylePart::Literal(text) => style.push_str(text),
            StylePart::Declaration { property, path } => {
                let (root, fields) = path.split_first()?;
                let mut value = local(root)?;
                for (index, field) in fields.iter().enumerate() {
                    match value {
                        serde_json::Value::Object(object) => match object.get(field) {
                            Some(next) => value = next,
                            None if index + 1 == fields.len() => {
                                value = &serde_json::Value::Null;
                            }
                            None => return None,
                        },
                        _ => return None,
                    }
                }
                match value {
                    serde_json::Value::Null | serde_json::Value::Bool(false) => {}
                    serde_json::Value::String(text) => {
                        style.push_str(property);
                        style.push_str(": ");
                        style.push_str(text);
                        style.push_str("; ");
                    }
                    _ => return None,
                }
            }
        }
    }
    Some(serde_json::Value::String(style))
}

/// Prop values are written in the host module's template, so a `var(--x)`
/// naming one of the host's tokens is qualified with the host module before
/// it crosses into a component from another module, whose own scope would
/// otherwise resolve it (`docs/spec/03-components.md` §3).
fn qualify_authored_module_tokens(
    theme: &mesh_core_theme::Theme,
    host_module_id: &str,
    props_json: &mut HashMap<String, serde_json::Value>,
) {
    for value in props_json.values_mut() {
        if let serde_json::Value::String(text) = value
            && let Some(qualified) = theme.qualify_module_token_references(host_module_id, text)
        {
            *text = qualified;
        }
    }
}

fn normalized_runtime_props_json(
    props: &ComponentCompositionProps,
    component: &mesh_core_component::ComponentFile,
) -> HashMap<String, serde_json::Value> {
    let mut normalized = runtime_props_json(&props.values);
    let definitions = component
        .props
        .as_ref()
        .map(|block| {
            block
                .props
                .iter()
                .map(|definition| (definition.name.as_str(), definition))
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or_default();

    for (key, value) in props.values.iter_values() {
        let Some(definition) = definitions.get(key.as_str()) else {
            continue;
        };
        let raw = value.to_json_value();
        let normalized_value = if props.bindings.get_by_name(key.as_str()).is_some() {
            mesh_core_component::json_to_prop_value_ref(&raw)
                .ok()
                .and_then(|value| mesh_core_component::normalize_prop_value(definition, value).ok())
        } else {
            let literal = value.to_legacy_string();
            mesh_core_component::parse_prop_literal(definition, &literal).ok()
        };
        match normalized_value {
            Some(value) => {
                normalized.insert(
                    key.as_str().to_string(),
                    mesh_core_component::prop_value_to_json(&value),
                );
            }
            None => {
                // Let host defaults/settings resolve this declared prop. An
                // invalid child value must not survive as a raw top-level
                // state field and accidentally shadow the typed projection.
                normalized.remove(key.as_str());
            }
        }
    }
    normalized
}

fn apply_prop_handler_calls(
    node: &mut WidgetNode,
    props: &AttributeMap,
    prop_handler_calls: &BTreeMap<String, EventHandlerCall>,
) {
    if prop_handler_calls.is_empty() {
        return;
    }
    let mut calls_by_token = HashMap::with_capacity(prop_handler_calls.len());
    for (prop_name, call) in prop_handler_calls {
        let Some(token) = props.get_by_name(prop_name.as_str()) else {
            continue;
        };
        calls_by_token.insert(token.as_str(), call);
    }
    if !calls_by_token.is_empty() {
        apply_indexed_prop_handler_calls(node, &calls_by_token);
    }
}

fn apply_indexed_prop_handler_calls(
    node: &mut WidgetNode,
    calls_by_token: &HashMap<&str, &EventHandlerCall>,
) {
    // Most event-handler-bearing nodes in an embedded subtree carry plain
    // script handler names, not one of the few prop-bound-call tokens, so
    // `handler_calls` is usually empty; start unallocated instead of
    // pre-sizing for every one of this node's handlers regardless of match.
    let mut handler_calls = Vec::new();
    for (event_name, handler) in &node.event_handlers {
        let Some(call) = calls_by_token.get(handler.as_str()) else {
            continue;
        };
        let mut args = call.args.clone();
        if let Some(local_call) = node.event_handler_calls.get(event_name) {
            args.extend(local_call.args.iter().cloned());
        }
        handler_calls.push((
            event_name.clone(),
            EventHandlerCall {
                handler: call.handler.clone(),
                args,
            },
        ));
    }
    for (event_name, call) in handler_calls {
        node.event_handlers
            .insert(event_name.clone(), call.handler.clone());
        node.event_handler_calls.insert(event_name, call);
    }
    for child in &mut node.children {
        apply_indexed_prop_handler_calls(child, calls_by_token);
    }
}

fn simple_state_binding(binding: &str) -> Option<String> {
    let trimmed = binding.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
        || trimmed.chars().next().is_some_and(|ch| ch.is_ascii_digit())
    {
        return None;
    }
    Some(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_elements::HandlerTarget;

    #[test]
    fn slot_instance_key_matches_legacy_format() {
        let mut interner = super::super::InstanceKeyInterner::default();
        let slot = interner.intern_slot("@mesh/panel/local:Toolbar", "main", "battery-status");
        assert_eq!(&*slot, "@mesh/panel/local:Toolbar/slot:main/battery-status");
        let repeated = interner.intern_slot("@mesh/panel/local:Toolbar", "main", "battery-status");
        assert!(std::sync::Arc::ptr_eq(&slot, &repeated));
        assert_eq!(
            &*interner.intern_embedded("@mesh/panel/local:Toolbar", "local", "BatteryStatus"),
            "@mesh/panel/local:Toolbar/local:BatteryStatus"
        );
        assert_eq!(
            &*interner.intern_embedded("@mesh/panel/local:Toolbar", "import", "audio_controls"),
            "@mesh/panel/local:Toolbar/import:audio_controls"
        );
    }

    fn handler_tree(child_count: usize) -> WidgetNode {
        let mut root = WidgetNode::new("box");
        root.event_handlers.insert("click".into(), "onClick".into());
        root.event_handlers
            .insert("pointermove".into(), "onMove".into());
        root.children = (0..child_count)
            .map(|index| {
                let mut child = WidgetNode::new("button");
                child
                    .event_handlers
                    .insert("click".into(), format!("onChild{index}").into());
                child
                    .event_handlers
                    .insert("pointermove".into(), "onMove".into());
                child
            })
            .collect();
        root
    }

    #[test]
    fn prop_handler_calls_still_bind_matching_handlers() {
        let mut node = handler_tree(2);
        node.event_handlers
            .insert("pointermove".into(), "move-prop-token".into());
        for child in &mut node.children {
            child
                .event_handlers
                .insert("pointermove".into(), "move-prop-token".into());
        }
        let props = AttributeMap::from([("onMoveProp".into(), "move-prop-token".into())]);
        let calls = BTreeMap::from([(
            "onMoveProp".into(),
            EventHandlerCall {
                handler: "handleMove".into(),
                args: vec![serde_json::json!("bound")],
            },
        )]);

        apply_prop_handler_calls(&mut node, &props, &calls);

        assert_eq!(
            node.event_handler_calls
                .get("pointermove")
                .map(|call| call.handler.as_str()),
            Some("handleMove")
        );
        assert_eq!(
            node.children[0]
                .event_handler_calls
                .get("pointermove")
                .map(|call| call.handler.as_str()),
            Some("handleMove")
        );
        assert_eq!(
            node.event_handlers.get("pointermove"),
            Some(&"handleMove".into())
        );
    }

    #[test]
    fn prop_handler_calls_link_by_prop_when_handler_values_match() {
        let mut node = WidgetNode::new("box");
        node.event_handlers
            .insert("click".into(), "primary-token".into());
        node.event_handlers
            .insert("pointerenter".into(), "secondary-token".into());
        let props = AttributeMap::from([
            ("onPrimary".into(), "primary-token".into()),
            ("onSecondary".into(), "secondary-token".into()),
        ]);
        let shared_handler = HandlerTarget::embedded("parent", "onShared");
        let calls = BTreeMap::from([
            (
                "onPrimary".into(),
                EventHandlerCall {
                    handler: shared_handler.clone(),
                    args: vec![serde_json::json!("primary")],
                },
            ),
            (
                "onSecondary".into(),
                EventHandlerCall {
                    handler: shared_handler.clone(),
                    args: vec![serde_json::json!("secondary")],
                },
            ),
        ]);

        apply_prop_handler_calls(&mut node, &props, &calls);

        assert_eq!(node.event_handlers.get("click"), Some(&shared_handler));
        assert_eq!(
            node.event_handlers.get("pointerenter"),
            Some(&shared_handler)
        );
        assert_eq!(
            node.event_handler_calls.get("click").map(|call| &call.args),
            Some(&vec![serde_json::json!("primary")])
        );
        assert_eq!(
            node.event_handler_calls
                .get("pointerenter")
                .map(|call| &call.args),
            Some(&vec![serde_json::json!("secondary")])
        );
    }

    #[test]
    fn prop_handler_calls_preserve_child_call_args_after_parent_args() {
        let mut node = WidgetNode::new("button");
        node.event_handlers
            .insert("click".into(), "select-prop-token".into());
        node.event_handler_calls.insert(
            "click".into(),
            EventHandlerCall {
                handler: "select-prop-token".into(),
                args: vec![serde_json::json!("item-id")],
            },
        );
        let props = AttributeMap::from([("onSelect".into(), "select-prop-token".into())]);
        let calls = BTreeMap::from([(
            "onSelect".into(),
            EventHandlerCall {
                handler: HandlerTarget::embedded("parent", "onSelect"),
                args: vec![serde_json::json!("parent-context")],
            },
        )]);

        apply_prop_handler_calls(&mut node, &props, &calls);

        let call = node.event_handler_calls.get("click").expect("click call");
        assert_eq!(call.handler, HandlerTarget::embedded("parent", "onSelect"));
        assert_eq!(
            call.args,
            vec![
                serde_json::json!("parent-context"),
                serde_json::json!("item-id")
            ]
        );
    }

    #[test]
    fn runtime_props_json_receives_only_public_typed_props() {
        let props = ComponentCompositionProps {
            values: AttributeMap::from([("label".into(), "Volume".into())]),
            bindings: AttributeMap::from([("hidden".into(), "isHidden".into())]),
            bind_this: Some("child".into()),
            ..Default::default()
        };

        let props_json = runtime_props_json(&props.values);

        assert_eq!(
            props_json.get("label"),
            Some(&serde_json::Value::String("Volume".into()))
        );
        assert_eq!(
            props.bindings.get(Prop::Hidden).map(String::as_str),
            Some("isHidden")
        );
        assert_eq!(props.bind_this.as_deref(), Some("child"));
    }

    #[test]
    fn runtime_props_json_preserves_structured_runtime_props() {
        let mut props = AttributeMap::new();
        props.insert_value(
            "items",
            serde_json::json!([
                {"id": "en", "text": "EN"},
                {"id": "sk", "text": "SK"},
            ]),
        );
        props.insert_value("config", serde_json::json!({"enabled": true}));
        props.insert("label", "Volume".into());
        // Text that only looks table-ish remains a scalar string.
        props.insert("weird", "[not json".into());

        let props_json = runtime_props_json(&props);

        assert_eq!(
            props_json.get("items"),
            Some(&serde_json::json!([
                {"id": "en", "text": "EN"},
                {"id": "sk", "text": "SK"},
            ]))
        );
        assert_eq!(
            props_json.get("config"),
            Some(&serde_json::json!({"enabled": true}))
        );
        assert_eq!(
            props_json.get("label"),
            Some(&serde_json::Value::String("Volume".into()))
        );
        assert_eq!(
            props_json.get("weird"),
            Some(&serde_json::Value::String("[not json".into()))
        );
    }

    #[test]
    fn declared_child_props_use_typed_static_and_dynamic_boundaries() {
        let component = mesh_core_component::parse_component(
            r#"
<props>
{
    count = { type = "number" },
    enabled = { type = "bool" },
    delay = { type = "duration" },
}
</props>
<template><box /></template>
"#,
        )
        .expect("component with typed props");
        let static_props = ComponentCompositionProps {
            values: AttributeMap::from([
                ("count".into(), "42".into()),
                ("enabled".into(), "".into()),
                ("delay".into(), "120ms".into()),
            ]),
            ..Default::default()
        };

        assert_eq!(
            normalized_runtime_props_json(&static_props, &component),
            HashMap::from([
                ("count".into(), serde_json::json!(42.0)),
                ("enabled".into(), serde_json::json!(true)),
                ("delay".into(), serde_json::json!(120.0)),
            ])
        );

        let mut dynamic_props = ComponentCompositionProps::default();
        dynamic_props
            .values
            .insert_value("count", serde_json::json!("42"));
        dynamic_props.bindings.insert("count", "count_value".into());
        assert!(!normalized_runtime_props_json(&dynamic_props, &component).contains_key("count"));
    }
}

impl FrontendSurfaceComponent {
    pub(super) fn bind_child_instance(
        &self,
        host_instance_key: &str,
        binding: &str,
        child_instance_key: &str,
    ) {
        // Live `bind:this`: parent and child share one thread VM, so the parent
        // env holds a proxy table forwarding straight to the child's live `_ENV`.
        // Reads see current values; calls run the child's real function and return
        // its real value synchronously — no snapshot, no queued call stubs.
        let runtimes = self.runtimes.lock().unwrap();
        let (Some(parent), Some(child)) = (
            runtimes.get(host_instance_key),
            runtimes.get(child_instance_key),
        ) else {
            return;
        };
        if let Err(source) = parent
            .script_ctx
            .install_live_binding(binding, &child.script_ctx)
        {
            tracing::warn!(
                component_id = %parent.module_id,
                binding = %binding,
                child_instance_key = %child_instance_key,
                error = %source,
                "failed to install live bound child instance proxy"
            );
            return;
        }
        if parent.script_ctx.reactive_effects_need_run() {
            self.reactive_binding_pending.set(true);
        }
        drop(runtimes);

        // Record the link so the parent's event handlers can re-sync this child
        // after a live cross-call mutates its `_ENV` directly.
        let mut bound_children = self.bound_children.borrow_mut();
        let links = bound_children
            .entry(self.instance_keys.borrow_mut().intern(host_instance_key))
            .or_default();
        if !links
            .iter()
            .any(|(b, key)| b == binding && key.as_ref() == child_instance_key)
        {
            links.push((
                binding.to_string(),
                self.instance_keys.borrow_mut().intern(child_instance_key),
            ));
        }
    }
}

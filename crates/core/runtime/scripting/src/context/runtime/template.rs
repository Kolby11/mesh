use super::super::ScriptError;
use super::super::lookup::{lua_err, map_lua_error};
use super::*;
use mesh_core_elements::TemplateLocals;
use mesh_core_expression::CompiledExpression;
use mlua::{LuaSerdeExt, Table, Value as LuaValue};
use serde_json::Value;
use std::sync::{Arc, Weak};

#[derive(Debug, Default)]
pub(super) struct TemplateLocalsCache {
    // Weak keeps the address unique without retaining the row or any enclosing rows.
    tables: std::collections::HashMap<usize, (Weak<TemplateLocals>, Table)>,
    until_sweep: usize,
}

impl TemplateLocalsCache {
    fn insert(&mut self, layer: &Arc<TemplateLocals>, table: Table) {
        const LIMIT: usize = 4096;
        if self.tables.len() == LIMIT {
            self.tables.clear();
            self.until_sweep = 0;
        }
        if self.until_sweep == 0 {
            self.tables.retain(|_, (row, _)| row.strong_count() != 0);
            // Amortize scans over the live set even when only a few rows change.
            self.until_sweep = self.tables.len().max(64);
        }
        self.until_sweep -= 1;
        self.tables
            .insert(Arc::as_ptr(layer) as usize, (Arc::downgrade(layer), table));
    }
}

#[derive(Clone, Debug)]
pub(super) enum ExpressionValue {
    Owned(Value),
    Shared(Arc<Value>),
}

impl ExpressionValue {
    fn into_owned(self) -> Value {
        match self {
            Self::Owned(value) => value,
            Self::Shared(value) => Arc::unwrap_or_clone(value),
        }
    }

    fn into_shared(self) -> Arc<Value> {
        match self {
            Self::Owned(value) => Arc::new(value),
            Self::Shared(value) => value,
        }
    }
}

impl ScriptContext {
    pub fn evaluate_template_expression(
        &self,
        expression: &str,
        locals: &serde_json::Map<String, Value>,
    ) -> Result<(Value, Vec<(String, String)>), ScriptError> {
        let expression = mesh_core_expression::compile_expression(expression)
            .map_err(|error| ScriptError::LuaError(error.to_string()))?;
        self.evaluate_compiled_template_expression(&expression, locals)
    }

    pub fn evaluate_compiled_template_expression(
        &self,
        expression: &CompiledExpression,
        locals: &serde_json::Map<String, Value>,
    ) -> Result<(Value, Vec<(String, String)>), ScriptError> {
        let empty_locals = locals.is_empty();
        let locals = if empty_locals {
            LuaValue::Nil
        } else {
            self.lua().to_value(locals).map_err(lua_err)?
        };
        self.evaluate_compiled_template_expression_value(expression, locals, empty_locals)
            .map(|(value, reads)| (value.into_owned(), reads))
    }

    /// Evaluate with the bindings of the enclosing `{#for}` iterations. Each
    /// iteration's bindings convert to Lua once, however many expressions
    /// read them.
    pub fn evaluate_compiled_template_expression_in(
        &self,
        expression: &CompiledExpression,
        locals: Option<&std::sync::Arc<mesh_core_elements::TemplateLocals>>,
    ) -> Result<(Value, Vec<(String, String)>), ScriptError> {
        self.evaluate_in_scope(expression, locals)
            .map(|(value, reads)| (value.into_owned(), reads))
    }

    /// Evaluate a loop source with the same dependencies as an ordinary
    /// expression. A cached array is shared with the caller until it is dropped.
    pub fn evaluate_template_iterable(
        &self,
        expression: &CompiledExpression,
        locals: Option<&Arc<TemplateLocals>>,
    ) -> Result<(Arc<Value>, Vec<(String, String)>), ScriptError> {
        self.evaluate_in_scope(expression, locals)
            .map(|(value, reads)| (value.into_shared(), reads))
    }

    fn evaluate_in_scope(
        &self,
        expression: &CompiledExpression,
        locals: Option<&Arc<TemplateLocals>>,
    ) -> Result<(ExpressionValue, Vec<(String, String)>), ScriptError> {
        // An expression that names no loop binding reads the same values in
        // every iteration, so it keeps the per-source result cache.
        let Some(locals) = locals.filter(|locals| {
            expression
                .referenced_identifiers()
                .iter()
                .any(|name| locals.contains_key(name))
        }) else {
            return self.evaluate_compiled_template_expression_value(
                expression,
                LuaValue::Nil,
                true,
            );
        };
        let table = self.template_locals_table(locals)?;
        self.evaluate_compiled_template_expression_value(expression, LuaValue::Table(table), false)
    }

    fn template_locals_table(
        &self,
        layer: &std::sync::Arc<mesh_core_elements::TemplateLocals>,
    ) -> Result<Table, ScriptError> {
        let key = Arc::as_ptr(layer) as usize;
        if let Some((_, table)) = self.template_locals_tables.lock().unwrap().tables.get(&key) {
            return Ok(table.clone());
        }
        let lua = self.lua();
        let table = lua.create_table().map_err(lua_err)?;
        let (name, value) = layer.binding();
        table
            .raw_set(name, lua.to_value(value).map_err(lua_err)?)
            .map_err(lua_err)?;
        if let Some(outer) = layer.outer() {
            let metatable = lua.create_table().map_err(lua_err)?;
            metatable
                .raw_set("__index", self.template_locals_table(outer)?)
                .map_err(lua_err)?;
            table.set_metatable(Some(metatable)).map_err(lua_err)?;
        }
        table.set_readonly(true);
        self.template_locals_tables
            .lock()
            .unwrap()
            .insert(layer, table.clone());
        Ok(table)
    }

    fn evaluate_compiled_template_expression_value(
        &self,
        expression: &CompiledExpression,
        locals: LuaValue,
        empty_locals: bool,
    ) -> Result<(ExpressionValue, Vec<(String, String)>), ScriptError> {
        self.evaluate_unlocated_template_expression(expression, locals, empty_locals)
            .map_err(|error| self.locate_template_expression_error(expression.source(), error))
    }

    fn evaluate_unlocated_template_expression(
        &self,
        expression: &CompiledExpression,
        locals: LuaValue,
        empty_locals: bool,
    ) -> Result<(ExpressionValue, Vec<(String, String)>), ScriptError> {
        let expression_source = expression.source();
        if empty_locals && !self.changed_public_members.is_empty() {
            let mut cache = self.template_expression_cache.lock().unwrap();
            let cached = cache
                .member_reads
                .get(expression_source)
                .zip(cache.values.get(expression_source))
                .filter(|(member_reads, _)| {
                    !member_reads.iter().any(|name| {
                        self.changed_public_members
                            .iter()
                            .any(|changed| changed == name)
                    })
                })
                .map(|(_, value)| value.clone());
            if let Some(value) = cached {
                cache.hits = cache.hits.saturating_add(1);
                return Ok((value, Vec::new()));
            }
        }
        let handle = self.template_expression_handle(expression_source)?;
        let previous_reads = {
            let mut tracked = self.tracked_service_fields.lock().unwrap();
            std::mem::take(&mut *tracked)
        };
        let evaluated = {
            let guard = self.begin_callback();
            self.service_context_state.lock().unwrap().enter_template();
            let evaluated = handle
                .closure
                .call::<LuaValue>(locals)
                .map_err(map_lua_error);
            self.service_context_state.lock().unwrap().exit_template();
            match evaluated {
                Ok(value) => guard
                    .finish()
                    .map(|()| value)
                    .map_err(ScriptError::ResourceLimit),
                Err(error) => Err(error),
            }
        };
        let expression_reads = self.finish_service_reads(previous_reads);
        let value = evaluated.and_then(|value| {
            // Evaluation can call back into Luau and mutate a nested row since
            // the last sync. A binding name or a table address alone is stale.
            if empty_locals
                && expression_reads.is_empty()
                && value.is_table()
                && let Some((fingerprint, synced)) =
                    self.compound_global_fingerprints.get(expression_source)
                && let Some(array) = synced.upgrade()
                && array.is_array()
                && lua_value_fingerprint(self.lua(), &value) == Some(*fingerprint)
            {
                return Ok(ExpressionValue::Shared(array));
            }
            if value.is_function() {
                return Err(ScriptError::LuaError(format!(
                    "`{expression_source}` is a function, and a template value must be data; \
                     call it here, or pass it to a component through a callback attribute \
                     named `on` followed by letters only, such as `onpick={{{expression_source}}}`, \
                     which the child reads as its global `onpick`"
                )));
            }
            self.lua()
                .from_value::<Value>(value)
                .map_err(lua_err)
                .map(|value| match value {
                    Value::Array(_) if empty_locals => ExpressionValue::Shared(Arc::new(value)),
                    _ => ExpressionValue::Owned(value),
                })
        });
        let reads: Vec<_> = expression_reads
            .into_iter()
            .flat_map(|(service, fields)| {
                fields
                    .into_iter()
                    .map(move |field| (service.clone(), field))
            })
            .collect();
        let mut cache = self.template_expression_cache.lock().unwrap();
        match cache.service_reads.get_mut(expression_source) {
            Some(dependencies) => dependencies.extend(reads.iter().cloned()),
            None => {
                cache.service_reads.insert(
                    expression_source.to_owned(),
                    reads.iter().cloned().collect(),
                );
            }
        }
        if handle.member_reads.is_some() {
            cache.sync_member_reads(expression_source, &handle);
            let calls_component_function = expression.calls_function();
            if calls_component_function && !cache.opaque_expressions.contains(expression_source) {
                cache.opaque_expressions.insert(expression_source.to_owned());
            }
            let cacheable = empty_locals
                && reads.is_empty()
                && !calls_component_function
                && cache.member_reads[expression_source]
                    .iter()
                    .all(|name| self.user_global_key_set.contains(name));
            if cacheable && let Ok(value) = &value {
                match cache.values.get_mut(expression_source) {
                    Some(cached) => *cached = value.clone(),
                    None => {
                        cache
                            .values
                            .insert(expression_source.to_string(), value.clone());
                    }
                }
            } else {
                cache.values.remove(expression_source);
            }
        }
        drop(cache);
        Ok((value?, reads))
    }

    /// Whether dirty public script members can affect an evaluated template
    /// expression. An empty dirty-name set is treated conservatively because
    /// explicit redraw requests and side channels dirty state without a name.
    pub fn dirty_state_affects_template(&self) -> bool {
        if !self.state.is_dirty() {
            return false;
        }
        if !self.template_dependencies_ready {
            return true;
        }
        if self.changed_public_members.is_empty() {
            return true;
        }
        let cache = self.template_expression_cache.lock().unwrap();
        !cache.opaque_expressions.is_empty()
            || self
                .changed_public_members
                .iter()
                .any(|name| cache.template_member_reads.contains(name))
    }

    /// The template expressions that read any public member written since the
    /// template last consumed this instance's state, together with those
    /// members. Function calls conservatively read every changed member because
    /// their captured dependencies may be hidden inside a lexical closure.
    /// `None` before complete evaluation or when a write carried no member name.
    pub fn template_expressions_reading_changes(&self) -> Option<(Vec<String>, Vec<String>)> {
        if !self.template_dependencies_ready || self.changed_public_members.is_empty() {
            return None;
        }
        let cache = self.template_expression_cache.lock().unwrap();
        let readers = cache
            .member_reads
            .iter()
            .filter(|(source, reads)| {
                cache.opaque_expressions.contains(*source)
                    || reads
                        .iter()
                        .any(|read| self.changed_public_members.contains(read))
            })
            .map(|(source, _)| source.clone())
            .collect();
        Some((readers, self.changed_public_members.clone()))
    }

    /// The indices of the items of array member `name` that changed since the
    /// template last consumed this instance's state, when every such write
    /// kept the array's length. `None` when the member is unchanged or a write
    /// was not item-local.
    pub fn changed_list_items(&self, name: &str) -> Option<&[usize]> {
        self.changed_public_members
            .iter()
            .any(|changed| changed == name)
            .then(|| self.changed_list_items.get(name)?.as_deref())
            .flatten()
    }

    /// Mark the pending public-member writes as applied without a template
    /// rebuild, after the caller re-evaluated every expression that reads them.
    pub fn consume_template_changes(&mut self) {
        // A list patched from its item delta was not re-evaluated, so a
        // memoized value of any expression reading it is stale.
        if self.changed_list_items.values().any(Option::is_some) {
            let cache = self.template_expression_cache.get_mut().unwrap();
            let TemplateExpressionCache {
                member_reads,
                values,
                ..
            } = &mut *cache;
            values.retain(|source, _| {
                member_reads.get(source).is_none_or(|reads| {
                    !reads.iter().any(|read| {
                        self.changed_list_items
                            .get(read)
                            .is_some_and(Option::is_some)
                    })
                })
            });
        }
        self.changed_public_members.clear();
        self.changed_list_items.clear();
        self.state.clear_dirty();
    }

    /// Evaluated expressions that consume changed service fields, including
    /// reads made inside lexical helper functions and keyed loop iterations.
    pub fn template_expressions_reading_service_fields(
        &self,
        fields: &[(String, String)],
    ) -> Option<Vec<String>> {
        if !self.template_dependencies_ready {
            return None;
        }
        let cache = self.template_expression_cache.lock().unwrap();
        Some(
            cache
                .service_reads
                .iter()
                .filter(|(source, reads)| {
                    fields.iter().any(|field| reads.contains(field))
                        || cache.member_reads.get(*source).is_some_and(|members| {
                            members.iter().any(|member| {
                                member == "last_service_update"
                                    || fields.iter().any(|(service, _)| member == service)
                            })
                        })
                })
                .map(|(source, _)| source.clone())
                .collect(),
        )
    }

    /// Services this context observes, split by where they were read:
    /// `(foreground, background)`. Foreground services were read only while
    /// evaluating template expressions; background services were read by
    /// effects, tasks, handlers or top-level script. Both are limited to
    /// services that still have tracked fields, so a cleared read set drops
    /// them. Sorted.
    pub fn service_read_origins(&self) -> (Vec<String>, Vec<String>) {
        let tracked: std::collections::HashSet<String> = self
            .tracked_service_fields
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, fields)| !fields.is_empty())
            .map(|(service, _)| service.clone())
            .collect();
        let state = self.service_context_state.lock().unwrap();
        let background = state.background_reads();
        let mut foreground: Vec<String> = state
            .foreground_reads()
            .iter()
            .filter(|service| tracked.contains(*service) && !background.contains(*service))
            .cloned()
            .collect();
        let mut background: Vec<String> = background
            .iter()
            .filter(|service| tracked.contains(*service))
            .cloned()
            .collect();
        foreground.sort();
        background.sort();
        (foreground, background)
    }

    /// Changes whenever [`Self::service_read_origins`] can change other than
    /// through the tracked fields that
    /// [`Self::service_observation_fingerprint`] already covers.
    pub fn service_read_origin_fingerprint(&self) -> u64 {
        self.service_context_state
            .lock()
            .unwrap()
            .read_origin_fingerprint()
    }

    /// Whether this runtime has completed a template evaluation, so its
    /// recorded read sets describe what the component actually consumes. Before
    /// that, an empty read set means "not yet known", not "reads nothing".
    pub fn template_dependencies_ready(&self) -> bool {
        self.template_dependencies_ready
    }

    /// Whether a write to the public member `name` can reach this component.
    ///
    /// Answers `true` until the first template evaluation completes, because
    /// an empty read set is not yet evidence of anything.
    pub fn observes_state_member(&self, name: &str) -> bool {
        if !self.template_dependencies_ready {
            return true;
        }
        self.template_expression_cache
            .lock()
            .unwrap()
            .template_member_reads
            .contains(name)
    }

    /// Mark the dependency set as authoritative after a complete component
    /// template evaluation, including the valid empty-set case.
    pub fn mark_template_dependencies_ready(&mut self) {
        self.template_dependencies_ready = true;
        self.changed_public_members.clear();
        self.changed_list_items.clear();
    }

    /// Drop memoized pure public-member expression values. Normal script and
    /// source lifecycle paths do this automatically; the explicit hook is
    /// useful when an owning runtime broadens an invalidation for reasons not
    /// represented in public script state.
    pub fn clear_template_expression_cache(&self) {
        *self.template_expression_cache.lock().unwrap() = TemplateExpressionCache::default();
    }

    #[cfg(test)]
    pub(in crate::context) fn template_expression_cache_contains(&self, expression: &str) -> bool {
        self.template_expression_cache
            .lock()
            .unwrap()
            .values
            .contains_key(expression)
    }

    #[cfg(test)]
    pub(in crate::context) fn template_expression_cache_hits(&self) -> u64 {
        self.template_expression_cache.lock().unwrap().hits
    }
}

impl super::vm::TemplateExpressionCache {
    pub(super) fn sync_member_reads(
        &mut self,
        source: &str,
        handle: &super::vm::TemplateExpressionHandle,
    ) {
        let Some(table) = &handle.member_reads else {
            return;
        };
        let version = table.raw_get::<Option<i64>>(0).ok().flatten().unwrap_or(0);
        if handle.synced_member_reads_version == Some(version)
            && self.member_reads.contains_key(source)
        {
            return;
        }
        let mut names: Vec<_> = table
            .pairs::<LuaValue, bool>()
            .filter_map(|entry| match entry {
                Ok((LuaValue::String(name), true)) => name.to_str().ok().map(|name| name.to_owned()),
                _ => None,
            })
            .collect();
        names.sort_unstable();
        self.template_member_reads.extend(names.iter().cloned());
        self.member_reads.insert(source.to_owned(), names);
        if let Some(cached) = self.handles.get_mut(source) {
            cached.synced_member_reads_version = Some(version);
        }
    }
}

impl ScriptContext {
    pub(super) fn template_expression_handle(
        &self,
        expression_source: &str,
    ) -> Result<super::vm::TemplateExpressionHandle, ScriptError> {
        if let Some(handle) = self
            .template_expression_cache
            .lock()
            .unwrap()
            .handles
            .get(expression_source)
        {
            return Ok(handle.clone());
        }
        let closures: Table = self
            .env()
            .get("__mesh_template_expressions")
            .map_err(map_lua_error)?;
        let closure: mlua::Function = closures.get(expression_source).map_err(map_lua_error)?;
        let member_reads = self
            .env()
            .get::<Table>("__mesh_template_expression_member_reads")
            .ok()
            .and_then(|all_reads| all_reads.get::<Table>(expression_source).ok());
        let handle = super::vm::TemplateExpressionHandle {
            closure,
            member_reads,
            synced_member_reads_version: None,
        };
        self.template_expression_cache
            .lock()
            .unwrap()
            .handles
            .insert(expression_source.to_owned(), handle.clone());
        Ok(handle)
    }
}

#[cfg(test)]
mod read_origin_tests {
    use crate::ScriptContext;
    use mesh_core_capability::CapabilitySet;
    use mesh_core_service::{
        ContractCapabilities, InterfaceCatalog, InterfaceContract, InterfaceProvider,
        parse_contract_version,
    };
    use serde_json::json;
    use std::collections::HashMap;

    fn catalog(interfaces: &[&str]) -> InterfaceCatalog {
        let mut catalog = InterfaceCatalog::default();
        for interface in interfaces {
            catalog.register_contract(InterfaceContract {
                interface: (*interface).into(),
                version: parse_contract_version("1.0").unwrap(),
                state_fields: Vec::new(),
                methods: Vec::new(),
                events: Vec::new(),
                types: HashMap::new(),
                capabilities: ContractCapabilities::default(),
            });
            catalog.register_provider(InterfaceProvider {
                interface: (*interface).into(),
                version: Some("1.0".into()),
                base_module: None,
                provider_module: format!("@test/{interface}"),
                backend_name: (*interface).into(),
                priority: 100,
            });
        }
        catalog
    }

    #[test]
    #[ignore = "release profile of a loop binding with existing service dependencies"]
    fn template_read_scope_profile() {
        let mut ctx = context();
        ctx.compile_and_execute_component("", &[], &["item + 1".to_string()])
            .unwrap();
        let expression = mesh_core_expression::compile_expression("item + 1").unwrap();
        let locals = serde_json::Map::from_iter([("item".into(), json!(41))]);
        for services in [0, 2, 16, 64] {
            for index in 0..services {
                ctx.tracked_service_fields.lock().unwrap().insert(
                    format!("service{index}"),
                    (0..8).map(|field| format!("field{field}")).collect(),
                );
            }
            for _ in 0..3 {
                let started = std::time::Instant::now();
                for _ in 0..10_000 {
                    let (value, reads) = ctx
                        .evaluate_compiled_template_expression(&expression, &locals)
                        .unwrap();
                    assert_eq!(value, 42);
                    assert!(reads.is_empty());
                }
                eprintln!(
                    "{services} services, 10000 expressions: {:?}",
                    started.elapsed()
                );
                assert_eq!(ctx.tracked_service_fields().len(), services);
            }
        }
    }

    #[test]
    fn synced_array_reuse_detects_nested_writes_before_the_next_sync() {
        let mut ctx = context();
        ctx.compile_and_execute_component(
            "rows = {} function fill() rows = {{id = 42}} end",
            &[],
            &["rows".into()],
        )
        .unwrap();
        ctx.call_handler("fill", &[]).unwrap();
        let expression = mesh_core_expression::compile_expression("rows").unwrap();
        let (original, _) = ctx.evaluate_template_iterable(&expression, None).unwrap();
        assert!(std::sync::Arc::ptr_eq(
            &original,
            &ctx.state.variables["rows"]
        ));
        let rows = ctx.env().get::<mlua::Table>("rows").unwrap();
        rows.get::<mlua::Table>(1).unwrap().set("id", 99).unwrap();
        let (changed, _) = ctx.evaluate_template_iterable(&expression, None).unwrap();
        assert_eq!(changed[0]["id"], 99);
        assert_eq!(original[0]["id"], 42);
    }

    #[test]
    fn loop_cache_reuses_live_layers_and_releases_retired_rows() {
        use mesh_core_elements::TemplateLocals;
        use std::sync::Arc;

        let mut ctx = context();
        ctx.load_script("ready = true").unwrap();
        let outer = Arc::new(TemplateLocals::bind(None, "group", json!("apps")));
        let table = ctx.template_locals_table(&outer).unwrap();
        for id in 0..256 {
            let row = Arc::new(TemplateLocals::bind(Some(outer.clone()), "id", json!(id)));
            let weak = Arc::downgrade(&row);
            let locals = ctx.template_locals_table(&row).unwrap();
            assert_eq!(locals.get::<i32>("id").unwrap(), id);
            assert_eq!(locals.get::<String>("group").unwrap(), "apps");
            drop(row);
            assert!(weak.upgrade().is_none());
        }
        assert_eq!(ctx.template_locals_table(&outer).unwrap(), table);
        assert!(ctx.template_locals_tables.lock().unwrap().tables.len() <= 65);
        ctx.uninit();
        assert!(ctx.template_locals_tables.lock().unwrap().tables.is_empty());
    }

    #[test]
    #[ignore = "release profile for replacing windowed template bindings"]
    fn template_locals_churn_profile() {
        use mesh_core_elements::TemplateLocals;
        use std::sync::Arc;

        let mut ctx = context();
        ctx.load_script("ready = true").unwrap();
        let lua = ctx.lua();
        lua.gc_collect().unwrap();
        let before = lua.used_memory();
        let mut rows = Vec::new();
        let start = std::time::Instant::now();
        for generation in 0..200 {
            let mut window = Vec::new();
            for index in 0..20 {
                let id = generation * 20 + index;
                let row = Arc::new(TemplateLocals::bind(
                    None,
                    "app",
                    json!({"id": id, "name": format!("Application {id}"), "running": true,
                           "icon": "test", "has_file": false, "status": "Installed"}),
                ));
                for _ in 0..5 {
                    std::hint::black_box(ctx.template_locals_table(&row).unwrap());
                }
                rows.push(Arc::downgrade(&row));
                window.push(row);
            }
        }
        let elapsed = start.elapsed();
        lua.gc_collect().unwrap();
        lua.gc_collect().unwrap();
        let retained = rows.iter().filter(|row| row.strong_count() != 0).count();
        eprintln!(
            "4000 rows, live={retained}, Lua bytes={}, time={elapsed:?}",
            lua.used_memory() as i64 - before as i64
        );
        assert_eq!(retained, 0);
    }

    fn context() -> ScriptContext {
        let mut ctx = ScriptContext::new(
            "@test/read-origins",
            CapabilitySet::from_ids(["service.audio.read", "service.power.read"]),
        )
        .unwrap();
        ctx.set_interface_catalog(catalog(&["mesh.audio", "mesh.power"]));
        ctx.apply_service_payload("audio", &json!({ "percent": 10 }));
        ctx.apply_service_payload("power", &json!({ "percent": 80 }));
        ctx
    }

    #[test]
    fn failed_expression_keeps_prior_and_partial_reads_separate() {
        let mut ctx = context();
        ctx.compile_and_execute_component(
            r#"audio = require("mesh.audio@>=1.0")
power = require("mesh.power@>=1.0")"#,
            &[],
            &["audio.percent".into(), "power.percent + missing()".into()],
        )
        .unwrap();
        let locals = serde_json::Map::new();
        ctx.evaluate_template_expression("audio.percent", &locals)
            .unwrap();
        assert!(
            ctx.evaluate_template_expression("power.percent + missing()", &locals)
                .is_err()
        );
        let tracked = ctx.tracked_service_fields();
        assert!(tracked["audio"].contains("percent"));
        assert!(tracked["power"].contains("percent"));
        let (_, reads) = ctx
            .evaluate_template_expression("audio.percent", &locals)
            .unwrap();
        assert!(reads.iter().all(|(service, _)| service == "audio"));
    }

    #[test]
    fn template_reads_are_foreground_and_effect_reads_are_background() {
        let mut ctx = context();
        ctx.compile_and_execute_component(
            r#"
audio = require("mesh.audio@>=1.0")
local power = require("mesh.power@>=1.0")
battery = 0
effect(function() battery = power.percent end)
"#,
            &[],
            &["audio.percent".to_string()],
        )
        .unwrap();

        let before_template = ctx.service_read_origin_fingerprint();
        ctx.evaluate_template_expression("audio.percent", &serde_json::Map::new())
            .unwrap();
        assert_eq!(ctx.service_read_origins().0, vec!["audio".to_string()]);
        let after_template = ctx.service_read_origin_fingerprint();
        assert_ne!(before_template, after_template);

        assert!(ctx.run_reactive_effects().is_empty());
        assert_eq!(
            ctx.service_read_origins(),
            (vec!["audio".to_string()], vec!["power".to_string()])
        );
    }

    #[test]
    fn a_service_read_by_template_and_handler_is_background() {
        let mut ctx = context();
        ctx.compile_and_execute_component(
            r#"
audio = require("mesh.audio@>=1.0")
level = 0
function sample() level = audio.percent end
"#,
            &[],
            &["audio.percent".to_string()],
        )
        .unwrap();
        ctx.evaluate_template_expression("audio.percent", &serde_json::Map::new())
            .unwrap();
        ctx.call_handler("sample", &[]).unwrap();
        assert_eq!(
            ctx.service_read_origins(),
            (Vec::new(), vec!["audio".to_string()])
        );
    }

    #[test]
    fn cleared_tracked_fields_drop_their_read_origins() {
        let mut ctx = context();
        ctx.compile_and_execute_component(
            "audio = require(\"mesh.audio@>=1.0\")",
            &[],
            &["audio.percent".to_string()],
        )
        .unwrap();
        ctx.evaluate_template_expression("audio.percent", &serde_json::Map::new())
            .unwrap();
        ctx.clear_tracked_service_fields();
        assert_eq!(ctx.service_read_origins(), (Vec::new(), Vec::new()));
    }
}

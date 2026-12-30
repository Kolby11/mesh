use super::super::{
    ScriptError,
    lookup::{lua_err, map_lua_error},
};
use super::*;
use mesh_core_elements::{CallbackHandle, HandlerTarget};
use mesh_core_expression::CompiledExpression;
use mlua::{Function, LuaSerdeExt, MultiValue, Table, Value as LuaValue, Variadic};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

const MAX_CALLBACK_BINDINGS: usize = 4096;
static NEXT_CALLBACK_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
pub(super) struct BoundCallback {
    id: u64,
    function: Function,
    scope: Weak<()>,
}

type BindingKey = (String, String);
#[derive(Debug, Default)]
pub(super) struct CallbackCache {
    functions: HashMap<(BindingKey, usize), Weak<BoundCallback>>,
    watches: HashMap<BindingKey, CallbackWatch>,
}
#[derive(Debug)]
struct CallbackWatch {
    expression: CompiledExpression,
    locals: Map<String, Value>,
    pointer: usize,
    lease: Option<Weak<BoundCallback>>,
}

impl ScriptContext {
    /// Bind a real function in the component's lexical scope and capture the
    /// rendered iteration's locals. No function value crosses JSON.
    pub fn bind_handler_expression(
        &self,
        expression: &CompiledExpression,
        locals: &Map<String, Value>,
        source: &str,
    ) -> Result<HandlerTarget, ScriptError> {
        self.bind_event_expression(expression, locals, source, false)?
            .ok_or_else(|| ScriptError::LuaError(format!("event binding `{source}` is disabled")))
    }

    /// The lifetime of the callbacks bound so far: it ends when the script
    /// reloads or unmounts, and they fail from then on.
    pub fn callback_scope(&self) -> Weak<()> {
        Arc::downgrade(&self.callback_scope)
    }

    pub fn bind_event_expression(
        &self,
        expression: &CompiledExpression,
        locals: &Map<String, Value>,
        source: &str,
        call_binding: bool,
    ) -> Result<Option<HandlerTarget>, ScriptError> {
        self.bind_unlocated_event_expression(expression, locals, source, call_binding)
            .map_err(|error| self.locate_template_expression_error(expression.source(), error))
    }

    fn bind_unlocated_event_expression(
        &self,
        expression: &CompiledExpression,
        locals: &Map<String, Value>,
        source: &str,
        call_binding: bool,
    ) -> Result<Option<HandlerTarget>, ScriptError> {
        let guard = self.begin_callback();
        let result =
            self.bind_unlocated_event_expression_inner(expression, locals, source, call_binding)?;
        guard.finish().map_err(ScriptError::ResourceLimit)?;
        Ok(result)
    }

    fn bind_unlocated_event_expression_inner(
        &self,
        expression: &CompiledExpression,
        locals: &Map<String, Value>,
        source: &str,
        call_binding: bool,
    ) -> Result<Option<HandlerTarget>, ScriptError> {
        let binding = (
            expression.source().to_owned(),
            serde_json::to_string(locals)
                .map_err(|error| ScriptError::LuaError(error.to_string()))?,
        );
        let mut key = (binding, 0);
        let target = |callback: Arc<BoundCallback>| HandlerTarget::Function {
            instance_key: None,
            source: source.into(),
            callback: CallbackHandle::new(callback.id, callback),
        };
        // The parser wraps event calls in deferred functions. Their arguments
        // run at dispatch, while a function reference can change at bind time.
        let deferred = call_binding && !expression.is_reference();
        if deferred
            && let Some(callback) = self
                .callbacks
                .lock()
                .unwrap()
                .functions
                .get(&key)
                .and_then(Weak::upgrade)
        {
            return Ok(Some(target(callback)));
        }
        let local_values = self.lua().to_value(locals).map_err(lua_err)?;
        let value = self.evaluate_handler_value(expression, local_values.clone())?;
        if matches!(value, LuaValue::Nil) {
            if expression.is_reference() {
                let key = key.0;
                let mut cache = self.callbacks.lock().unwrap();
                cache.watches.retain(|_, watch| {
                    watch
                        .lease
                        .as_ref()
                        .is_none_or(|lease| lease.strong_count() != 0)
                });
                if !cache.watches.contains_key(&key) && cache.watches.len() >= MAX_CALLBACK_BINDINGS
                {
                    return Err(ScriptError::LuaError(format!(
                        "component callback reference limit of {MAX_CALLBACK_BINDINGS} exceeded"
                    )));
                }
                cache.watches.insert(
                    key,
                    CallbackWatch {
                        expression: expression.clone(),
                        locals: locals.clone(),
                        pointer: 0,
                        lease: None,
                    },
                );
            }
            return Ok(None);
        }
        let (function, value_pointer) = match value {
            LuaValue::Function(function) => {
                let pointer = function.to_pointer() as usize;
                (function, pointer)
            }
            LuaValue::Table(channel) if self.is_self_event_channel(&channel) => {
                let pointer = channel.to_pointer() as usize;
                let fire: Function = channel.get("fire").map_err(map_lua_error)?;
                let function = self
                    .lua()
                    .create_function(move |_, args: mlua::Variadic<LuaValue>| {
                        fire.call::<()>((
                            channel.clone(),
                            args.first().cloned().unwrap_or(LuaValue::Nil),
                        ))
                    })
                    .map_err(map_lua_error)?;
                (function, pointer)
            }
            _ => {
                return Err(ScriptError::LuaError(format!(
                    "event binding `{source}` must produce a Luau function or self event channel"
                )));
            }
        };
        if !call_binding {
            key.1 = value_pointer;
        }
        let mut cache = self.callbacks.lock().unwrap();
        let pointer = key.1;
        if !deferred && let Some(callback) = cache.functions.get(&key).and_then(Weak::upgrade) {
            if expression.is_reference() {
                cache.watches.insert(
                    key.0,
                    CallbackWatch {
                        expression: expression.clone(),
                        locals: locals.clone(),
                        pointer,
                        lease: Some(Arc::downgrade(&callback)),
                    },
                );
            }
            return Ok(Some(target(callback)));
        }
        if cache.functions.len() >= MAX_CALLBACK_BINDINGS {
            cache.functions.retain(|_, weak| weak.strong_count() != 0);
            cache.watches.retain(|_, watch| {
                watch
                    .lease
                    .as_ref()
                    .is_none_or(|lease| lease.strong_count() != 0)
            });
        }
        if cache.functions.len() >= MAX_CALLBACK_BINDINGS {
            return Err(ScriptError::LuaError(format!(
                "component callback binding limit of {MAX_CALLBACK_BINDINGS} exceeded"
            )));
        }
        let binders: Table = self
            .env()
            .get("__mesh_template_callback_binders")
            .map_err(map_lua_error)?;
        let binder: Function = binders.get(expression.source()).map_err(map_lua_error)?;
        let bound: Function = binder
            .call((function, local_values))
            .map_err(map_lua_error)?;
        let scope = Arc::downgrade(&self.callback_scope);
        let guard_scope = scope.clone();
        let accessed = self.live_binding_external_accessed.clone();
        let owner_budget = self.budget.clone();
        let realm_budget = self.realm_policy.budget();
        let function = self
            .lua()
            .create_function(move |lua, args: Variadic<LuaValue>| {
                if guard_scope.upgrade().is_none() {
                    return Err(mlua::Error::runtime(
                        "callback owner was reloaded or unmounted",
                    ));
                }
                accessed.store(true, Ordering::Release);
                let guard = owner_budget.begin_context_callback(&realm_budget, lua);
                let result = bound.call::<MultiValue>(args)?;
                guard.finish().map_err(mlua::Error::external)?;
                Ok(result)
            })
            .map_err(map_lua_error)?;
        let callback = Arc::new(BoundCallback {
            id: NEXT_CALLBACK_ID.fetch_add(1, Ordering::Relaxed),
            function,
            scope,
        });
        if expression.is_reference() {
            cache.watches.insert(
                key.0.clone(),
                CallbackWatch {
                    expression: expression.clone(),
                    locals: locals.clone(),
                    pointer,
                    lease: Some(Arc::downgrade(&callback)),
                },
            );
        }
        cache.functions.insert(key, Arc::downgrade(&callback));
        Ok(Some(target(callback)))
    }

    fn is_self_event_channel(&self, channel: &Table) -> bool {
        self.env()
            .raw_get::<Table>("__mesh_self_event_channels")
            .ok()
            .is_some_and(|registry| {
                registry.pairs::<String, Table>().any(|entry| {
                    entry.is_ok_and(|(_, registered)| {
                        registered.to_pointer() == channel.to_pointer()
                    })
                })
            })
    }

    fn evaluate_handler_value(
        &self,
        expression: &CompiledExpression,
        locals: LuaValue,
    ) -> Result<LuaValue, ScriptError> {
        let source = expression.source();
        let handle = self.template_expression_handle(source)?;
        let previous = std::mem::take(&mut *self.tracked_service_fields.lock().unwrap());
        let result = handle
            .closure
            .call::<LuaValue>(locals)
            .map_err(map_lua_error);
        let reads = self.finish_service_reads(previous);
        let mut cache = self.template_expression_cache.lock().unwrap();
        cache.sync_member_reads(source, &handle);
        let dependencies = reads.into_iter().flat_map(|(service, fields)| {
            fields.into_iter().map(move |field| (service.clone(), field))
        });
        if let Some(known) = cache.service_reads.get_mut(source) {
            known.extend(dependencies);
        } else {
            cache.service_reads.insert(source.to_owned(), dependencies.collect());
        }
        result
    }

    /// Mark the state dirty when a live reference handler now resolves to
    /// another function. A reference that names no loop binding resolves alike
    /// in every iteration, so it is evaluated once for all of them.
    pub(super) fn synchronize_callback_references(&mut self) {
        let mut watches = std::mem::take(&mut self.callbacks.get_mut().unwrap().watches);
        watches.retain(|_, watch| {
            watch
                .lease
                .as_ref()
                .is_none_or(|lease| lease.strong_count() != 0)
        });
        if watches.is_empty() {
            return;
        }
        let guard = self.begin_callback();
        let mut changed = false;
        let mut shared: HashMap<&str, usize> = HashMap::new();
        for watch in watches.values_mut() {
            let CallbackWatch {
                expression,
                locals,
                pointer: previous,
                ..
            } = watch;
            let reads_locals = expression
                .referenced_identifiers()
                .iter()
                .any(|name| locals.contains_key(name));
            let pointer = if reads_locals {
                self.lua()
                    .to_value(locals)
                    .map_or(0, |locals| self.resolve_reference(expression, locals))
            } else {
                *shared
                    .entry(expression.source())
                    .or_insert_with(|| self.resolve_reference(expression, LuaValue::Nil))
            };
            if pointer != *previous {
                *previous = pointer;
                changed = true;
            }
        }
        drop(shared);
        self.callbacks.lock().unwrap().watches = watches;
        let _ = guard.finish();
        if changed {
            self.state.invalidate_function_binding();
            self.changed_public_members.clear();
            self.changed_list_items.clear();
        }
    }

    /// The address of the function or event channel a handler reference reads,
    /// or 0 when it reads neither.
    fn resolve_reference(&self, expression: &CompiledExpression, locals: LuaValue) -> usize {
        match self.evaluate_handler_value(expression, locals) {
            Ok(LuaValue::Function(function)) => function.to_pointer() as usize,
            Ok(LuaValue::Table(channel)) if self.is_self_event_channel(&channel) => {
                channel.to_pointer() as usize
            }
            _ => 0,
        }
    }

    pub fn call_callback(
        &mut self,
        callback: &CallbackHandle,
        args: &[Value],
    ) -> Result<(), ScriptError> {
        self.ensure_initialized()?;
        let bound = callback
            .downcast_ref::<BoundCallback>()
            .ok_or_else(|| ScriptError::LuaError("invalid function callback handle".into()))?;
        if !bound.scope.ptr_eq(&Arc::downgrade(&self.callback_scope))
            || bound.scope.upgrade().is_none()
        {
            return Err(ScriptError::LuaError(
                "callback belongs to a retired or different component environment".into(),
            ));
        }
        let guard = self.begin_callback();
        let mut values = MultiValue::new();
        for value in args {
            values.push_back(self.lua().to_value(value).map_err(lua_err)?);
        }
        bound.function.call::<()>(values).map_err(map_lua_error)?;
        guard.finish().map_err(ScriptError::ResourceLimit)?;
        self.sync_state_from_lua();
        self.sync_side_channels();
        self.live_binding_external_accessed
            .store(false, Ordering::Release);
        Ok(())
    }

    pub fn set_initial_callback_props(
        &mut self,
        callbacks: BTreeMap<mesh_core_elements::AttrKey, HandlerTarget>,
    ) {
        self.initial_callback_props = callbacks;
    }

    /// Install function-valued public inputs, restoring authored bindings when
    /// an input is removed. Guards and Lua upvalues retain the defining scope.
    pub fn set_callback_props(
        &mut self,
        callbacks: &BTreeMap<mesh_core_elements::AttrKey, HandlerTarget>,
    ) -> Result<(), ScriptError> {
        self.ensure_initialized()?;
        let removed = self
            .callback_props
            .keys()
            .filter(|key| !callbacks.contains_key(key.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        for name in removed {
            if let Some((_, original)) = self.callback_props.remove(&name) {
                self.env().set(name, original).map_err(map_lua_error)?;
            }
        }
        for (name, target) in callbacks {
            let HandlerTarget::Function { callback, .. } = target else {
                return Err(ScriptError::LuaError(
                    "component callback props require function values".into(),
                ));
            };
            let bound = callback
                .downcast_ref::<BoundCallback>()
                .ok_or_else(|| ScriptError::LuaError("invalid component callback handle".into()))?;
            if bound.scope.upgrade().is_none() {
                return Err(ScriptError::LuaError(
                    "component callback owner is no longer mounted".into(),
                ));
            }
            let current = self
                .env()
                .get::<LuaValue>(name.as_str())
                .map_err(map_lua_error)?;
            if self
                .callback_props
                .get(name.as_str())
                .is_some_and(|(id, _)| *id == bound.id)
                && matches!(&current, LuaValue::Function(function) if function.to_pointer() == bound.function.to_pointer())
            {
                continue;
            }
            let original = match self.callback_props.remove(name.as_str()) {
                Some((id, original)) if id != bound.id => original,
                _ => current,
            };
            self.env()
                .set(name.as_str(), bound.function.clone())
                .map_err(map_lua_error)?;
            self.callback_props
                .insert(name.as_str().into(), (bound.id, original));
        }
        Ok(())
    }
}

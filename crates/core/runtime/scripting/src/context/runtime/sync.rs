use super::*;
use crate::ScriptError;
use mesh_core_elements::VariableStore;
use mlua::{LuaSerdeExt, Value as LuaValue};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, atomic::Ordering};

/// Record a changed public member for the template-dependency gate.
///
/// The list is only cleared by a complete template evaluation. A frame whose
/// writes touch no template input never rebuilds, so pushing blindly would let
/// a member that changes every frame grow the list without bound and make the
/// gate's scan progressively slower.
///
/// Memoized template values that read the member are dropped here, because the
/// build that consumes the change need not evaluate every expression.
pub(super) fn record_changed_public_member(
    changed: &mut Vec<String>,
    expressions: &Mutex<TemplateExpressionCache>,
    name: &str,
) {
    let mut cache = expressions.lock().unwrap();
    let TemplateExpressionCache {
        member_reads,
        values,
        ..
    } = &mut *cache;
    values.retain(|source, _| {
        member_reads
            .get(source)
            .is_none_or(|reads| reads.iter().all(|read| read != name))
    });
    if changed.iter().any(|recorded| recorded == name) {
        return;
    }
    changed.push(name.to_owned());
}

/// Merge one write's item delta into a member's pending delta. A write
/// without one leaves the member with no item-local delta until consumed.
pub(super) fn record_changed_items(
    changed: &mut HashMap<String, Option<Vec<usize>>>,
    name: &str,
    delta: Option<Vec<usize>>,
) {
    match (changed.get_mut(name), delta) {
        (Some(Some(pending)), Some(delta)) => {
            pending.extend(delta);
            pending.sort_unstable();
            pending.dedup();
        }
        (Some(pending), None) => *pending = None,
        (Some(None), Some(_)) => {}
        (None, delta) => {
            changed.insert(name.to_owned(), delta);
        }
    }
}

/// The indices at which two equal-length arrays differ; `None` for any other
/// pair of values.
pub(super) fn array_item_delta(previous: &Value, next: &Value) -> Option<Vec<usize>> {
    let (Value::Array(previous), Value::Array(next)) = (previous, next) else {
        return None;
    };
    (previous.len() == next.len()).then(|| {
        previous
            .iter()
            .zip(next)
            .enumerate()
            .filter(|(_, (previous, next))| {
                !crate::context::state::reactive_values_equal(previous, next)
            })
            .map(|(index, _)| index)
            .collect()
    })
}

// A component model can wrap a flat list in an object with scalar fields.
// Only descend into one list layer. Complex and cyclic tables use mlua.
fn record_model(lua: &mlua::Lua, value: &LuaValue) -> Option<Value> {
    let table = value.as_table()?;
    if table.raw_len() == 0 {
        record_fields(table, Some(lua))
    } else {
        scalar_records(lua, table)
    }
}

// A length change invalidates the whole list, but an ordered filter or its
// reversal can move surviving JSON records without serializing them again.
fn resized_records(
    lua: &mlua::Lua,
    table: &mlua::Table,
    previous: &[Value],
) -> Option<(Vec<Value>, Vec<(usize, usize)>)> {
    let len = table.raw_len();
    let common = len.min(previous.len());
    if len == previous.len()
        || common < 16
        || len >= i32::MAX as usize
        || table
            .metatable()
            .is_some_and(|meta| meta != lua.array_metatable())
    {
        return None;
    }
    let mut moves = Vec::with_capacity(common);
    let mut complete = false;
    // SAFETY: the input table occupies slot 1. Each raw read pushes a row
    // into slot 2. Discard its unconsumed key/value before the next probe.
    unsafe {
        lua.exec_raw::<()>(table, |state| {
            use mlua::ffi;
            if ffi::lua_checkstack(state, 5) != 0 {
                let (mut old, mut new) = (0, 0);
                while old < previous.len() && new < len {
                    if ffi::lua_rawgeti(state, 1, (new + 1) as ffi::lua_Integer) != ffi::LUA_TTABLE
                    {
                        break;
                    }
                    if stack_record_matches(state, &previous[old]) {
                        moves.push((old, new));
                        old += 1;
                        new += 1;
                    } else if len < previous.len() {
                        old += 1;
                    } else {
                        new += 1;
                    }
                    ffi::lua_settop(state, 1);
                }
                complete = moves.len() == common
                    && ffi::lua_rawgeti(state, 1, (len + 1) as ffi::lua_Integer) == ffi::LUA_TNIL;
            }
            ffi::lua_settop(state, 0);
        })
        .ok()?;
    }
    if !complete {
        return None;
    }
    // Finish all fallible conversions before taking any records out of state.
    let mut rows = Vec::with_capacity(len.min(4096));
    let mut retained = moves.iter().peekable();
    for index in 0..len {
        if retained.next_if(|(_, new)| *new == index).is_some() {
            rows.push(Value::Null);
        } else {
            let row = table.raw_get::<mlua::Table>(index + 1).ok()?;
            rows.push(record_fields(&row, None)?);
        }
    }
    Some((rows, moves))
}

/// `value` as data, reusing the rows it shares with `previous`, the data of
/// the value it replaces. Returns `previous` itself when nothing differs.
pub(super) fn table_data_from_previous(
    lua: &mlua::Lua,
    value: &LuaValue,
    previous: Option<&Arc<Value>>,
) -> Option<Arc<Value>> {
    if let Some(table) = value.as_table()
        && let Some(data) = previous
        && let Some(rows) = data.as_array()
    {
        if let Some(changes) = sparse_record_changes(lua, table, rows) {
            if changes.is_empty() {
                return Some(Arc::clone(data));
            }
            let mut rows = rows.clone();
            for (index, row) in changes {
                rows[index] = row;
            }
            return Some(Arc::new(Value::Array(rows)));
        }
        if let Some((mut resized, moves)) = resized_records(lua, table, rows) {
            for (old, new) in moves {
                resized[new] = rows[old].clone();
            }
            return Some(Arc::new(Value::Array(resized)));
        }
    }
    record_model(lua, value)
        .or_else(|| lua.from_value(value.clone()).ok())
        .map(Arc::new)
}

fn sparse_record_changes(
    lua: &mlua::Lua,
    table: &mlua::Table,
    previous: &[Value],
) -> Option<Vec<(usize, Value)>> {
    if previous.len() < 16
        || previous.len() >= i32::MAX as usize
        || table.raw_len() != previous.len()
        || table
            .metatable()
            .is_some_and(|meta| meta != lua.array_metatable())
    {
        return None;
    }
    let mut changed = Vec::new();
    let mut complete = false;
    // SAFETY: the list is the sole argument at slot 1. Only raw reads are
    // performed and no borrowed string survives its stack slot. The frame
    // is cleared even on fallback, including after a partially scanned row.
    unsafe {
        lua.exec_raw::<()>(table, |state| {
            use mlua::ffi;
            if ffi::lua_checkstack(state, 5) != 0 {
                complete =
                    previous.iter().enumerate().all(|(index, old)| {
                        if ffi::lua_rawgeti(state, 1, (index + 1) as ffi::lua_Integer)
                            != ffi::LUA_TTABLE
                        {
                            return false;
                        }
                        if !stack_record_matches(state, old) {
                            if changed.len() >= 4 {
                                return false;
                            }
                            changed.push(index);
                        }
                        ffi::lua_settop(state, 1);
                        true
                    }) && ffi::lua_rawgeti(state, 1, (previous.len() + 1) as ffi::lua_Integer)
                        == ffi::LUA_TNIL;
            }
            ffi::lua_settop(state, 0);
        })
        .ok()?;
    }
    if !complete {
        return None;
    }
    // Stage edits before touching state so an unsupported final row can
    // still fall back to the full serde conversion.
    let mut patches = Vec::with_capacity(changed.len());
    for index in changed {
        let row = table.raw_get::<mlua::Table>(index + 1).ok()?;
        let new = record_fields(&row, None)?;
        if !crate::context::state::reactive_values_equal(&previous[index], &new) {
            patches.push((index, new));
        }
    }
    Some(patches)
}

// The caller owns a table at slot 2 and resets the stack after each row.
// Reading strings in place avoids an mlua registry handle per key and value.
unsafe fn stack_record_matches(state: *mut mlua::ffi::lua_State, previous: &Value) -> bool {
    use mlua::ffi;
    let Some(fields) = previous.as_object() else {
        return false;
    };
    unsafe {
        if ffi::lua_getmetatable(state, 2) != 0 {
            return false;
        }
        let mut count = 0;
        ffi::lua_pushnil(state);
        while ffi::lua_next(state, 2) != 0 {
            if ffi::lua_type(state, -2) != ffi::LUA_TSTRING {
                return false;
            }
            let mut len = 0;
            let key = ffi::lua_tolstring(state, -2, &mut len);
            let Ok(key) = std::str::from_utf8(std::slice::from_raw_parts(key.cast::<u8>(), len))
            else {
                return false;
            };
            if key.starts_with("$serde_json::") {
                return false;
            }
            let same = match (fields.get(key), ffi::lua_type(state, -1)) {
                (Some(Value::Bool(old)), ffi::LUA_TBOOLEAN) => {
                    *old == (ffi::lua_toboolean(state, -1) != 0)
                }
                (Some(Value::Number(old)), ffi::LUA_TNUMBER) => {
                    old.as_f64() == Some(ffi::lua_tonumber(state, -1))
                }
                (Some(Value::String(old)), ffi::LUA_TSTRING) => {
                    let text = ffi::lua_tolstring(state, -1, &mut len);
                    old.as_bytes() == std::slice::from_raw_parts(text.cast::<u8>(), len)
                }
                _ => false,
            };
            if !same {
                return false;
            }
            count += 1;
            ffi::lua_pop(state, 1);
        }
        count == fields.len()
    }
}

fn scalar_records(lua: &mlua::Lua, table: &mlua::Table) -> Option<Value> {
    let len = table.raw_len();
    if len == 0
        || table
            .metatable()
            .is_some_and(|meta| meta != lua.array_metatable())
    {
        return None;
    }
    let mut rows = Vec::new();
    for row in table.sequence_values::<LuaValue>() {
        let LuaValue::Table(row) = row.ok()? else {
            return None;
        };
        let fields = record_fields(&row, None)?;
        if rows.is_empty() {
            rows.reserve(len.min(4096));
        }
        rows.push(fields);
    }
    (rows.len() == len).then_some(Value::Array(rows))
}

fn record_fields(row: &mlua::Table, lists: Option<&mlua::Lua>) -> Option<Value> {
    if row.has_metatable() || row.raw_len() != 0 {
        return None;
    }
    let mut fields = serde_json::Map::new();
    row.for_each::<LuaValue, LuaValue>(|key, value| {
        let LuaValue::String(key) = key else {
            return Err(mlua::Error::runtime("non-string record key"));
        };
        let key = key.to_str()?;
        if key.starts_with("$serde_json::") {
            return Err(mlua::Error::runtime("reserved record key"));
        }
        let value = match value {
            LuaValue::String(text) => Value::String(text.to_str()?.to_owned()),
            LuaValue::Integer(n) => Value::from(n),
            LuaValue::Number(n) => Value::from(n),
            LuaValue::Boolean(b) => Value::Bool(b),
            LuaValue::Table(table) => lists
                .and_then(|lua| scalar_records(lua, &table))
                .ok_or_else(|| mlua::Error::runtime("complex record field"))?,
            _ => return Err(mlua::Error::runtime("unsupported record field")),
        };
        fields.insert(key.to_owned(), value);
        Ok(())
    })
    .ok()?;
    Some(Value::Object(fields))
}

impl ScriptContext {
    /// Record a written public member for template patching and mark the
    /// computeds that read it.
    pub(super) fn record_member_change(&mut self, name: &str, delta: Option<Vec<usize>>) {
        record_changed_public_member(
            &mut self.changed_public_members,
            &self.template_expression_cache,
            name,
        );
        record_changed_items(&mut self.changed_list_items, name, delta);
        self.invalidate_computed_readers(name);
    }

    /// Sync Lua globals back into ScriptState.
    ///
    /// Any global assigned by the script (i.e. not in the builtin snapshot,
    /// not prefixed with `__`, and not a function) is reactive state and gets
    /// synced to the template. Local variables are never synced.
    pub(in crate::context) fn sync_state_from_lua(&mut self) {
        let _span = tracing::debug_span!("sync_state_from_lua", module = %self.module_id).entered();
        let mut published = self
            .pending_js_model
            .as_ref()
            .and_then(|pending| pending.take());
        if !self.user_globals_discovered {
            // Full scan: discover all user globals (runs once per load_script).
            let user_globals: Vec<(String, LuaValue)> = self
                .env()
                .pairs::<String, LuaValue>()
                .filter_map(|result| result.ok())
                .filter(|(key, value)| {
                    !key.starts_with("__")
                        && !self.builtin_globals.contains(key)
                        && !matches!(value, LuaValue::Function(_))
                })
                .collect();
            for (name, lua_value) in user_globals {
                if self.adopt_raw_computed(&name, &lua_value) {
                    continue;
                }
                let proxy_value = is_proxyable_lua_scalar(&lua_value).then(|| lua_value.clone());
                if let Ok(value) = self.lua().from_value::<Value>(lua_value) {
                    self.state.set(name.clone(), value);
                    self.user_global_key_set.insert(name.clone());
                    self.user_global_keys.push(name.clone());
                    if let Some(proxy_value) = proxy_value {
                        let _ = self.proxy_scalar_global(&name, proxy_value);
                    }
                }
            }
            self.assigned_global_keys.lock().unwrap().clear();
            self.pending_assigned_global_keys
                .store(false, Ordering::Release);
            self.user_globals_discovered = true;
        } else {
            // Compound globals remain raw in `_ENV` because their tables can be
            // mutated in place. Scalars are absent from the raw table and only
            // need a read when `__newindex` records an assignment.
            let mut newly_proxyable = Vec::new();
            let mut adopted = Vec::new();
            for key in &self.user_global_keys {
                if self.proxied_scalar_global_keys.contains(key)
                    || self.computed_global_names.contains(key)
                {
                    continue;
                }
                let raw = self.env().raw_get::<LuaValue>(key.as_str());
                if let Ok(lua_value) = &raw
                    && self
                        .computeds
                        .as_ref()
                        .and_then(|computeds| computeds.handle_id(lua_value))
                        .is_some()
                {
                    adopted.push((key.clone(), lua_value.clone()));
                    continue;
                }
                // Only an absent raw value needs the `__index` lookup, and not
                // when the state already lacks the member: an assignment since
                // then would have left a raw value.
                let current = match raw {
                    Ok(LuaValue::Nil)
                        if !self.state.variables.contains_key(key)
                            && self
                                .computeds
                                .as_ref()
                                .is_none_or(|computeds| computeds.global(key).is_none()) =>
                    {
                        continue;
                    }
                    Ok(LuaValue::Nil) => self.env().get::<LuaValue>(key.as_str()),
                    raw => raw,
                };
                if let Ok(lua_value) = current {
                    if matches!(lua_value, LuaValue::Nil) {
                        if self.state.remove(key) {
                            record_changed_public_member(
                                &mut self.changed_public_members,
                                &self.template_expression_cache,
                                key,
                            );
                            record_changed_items(&mut self.changed_list_items, key, None);
                            if let Some(computeds) = &self.computeds {
                                computeds.invalidate_member(key);
                            }
                        }
                        continue;
                    }
                    if !matches!(lua_value, LuaValue::Nil | LuaValue::Function(_)) {
                        if is_proxyable_lua_scalar(&lua_value) {
                            newly_proxyable.push((key.clone(), lua_value.clone()));
                        }
                        if self
                            .state
                            .get_ref(key)
                            .is_some_and(|current| lua_scalar_matches_json(&lua_value, current))
                        {
                            continue;
                        }
                        let fingerprint = matches!(lua_value, LuaValue::Table(_))
                            .then(|| lua_value_fingerprint(self.lua(), &lua_value))
                            .flatten();
                        if let Some(fingerprint) = fingerprint
                            && let Some((previous, synced)) =
                                self.compound_global_fingerprints.get(key)
                            && *previous == fingerprint
                            && self
                                .state
                                .get_ref(key)
                                .is_some_and(|value| std::ptr::eq(value, synced.as_ptr()))
                        {
                            continue;
                        }
                        // Queued work may have changed the table since QuickJS returned.
                        let converted = if key == "model" {
                            published
                                .take()
                                .filter(|(hash, _)| Some(*hash) == fingerprint)
                                .map(|(_, value)| value)
                        } else {
                            None
                        };
                        // A bare loop source can retain the old array in the
                        // expression cache. A size change invalidates that value,
                        // but its dependency tracking must survive the rebuild.
                        if let Some(table) = lua_value.as_table()
                            && let Some(Value::Array(previous)) = self.state.get_ref(key)
                            && previous.len() != table.raw_len()
                        {
                            self.template_expression_cache
                                .get_mut()
                                .unwrap()
                                .values
                                .remove(key);
                        }
                        let generation = self.state.mutation_generation();
                        let delta = if converted.is_none()
                            && let Some(table) = lua_value.as_table()
                            && let Some(Value::Array(previous)) = self.state.get_ref(key)
                            && let Some(patches) =
                                sparse_record_changes(self.lua(), table, previous)
                        {
                            let delta = patches.iter().map(|(index, _)| *index).collect();
                            self.state.patch_records(key, patches);
                            Some(delta)
                        } else if converted.is_none()
                            && let Some(table) = lua_value.as_table()
                            && let Some(Value::Array(previous)) = self.state.get_ref(key)
                            && self
                                .state
                                .variables
                                .get(key)
                                .is_some_and(|rows| std::sync::Arc::strong_count(rows) == 1)
                            && let Some((rows, moves)) =
                                resized_records(self.lua(), table, previous)
                        {
                            self.state.replace_records(key, rows, moves);
                            None
                        } else {
                            let Some(value) = converted
                                .or_else(|| record_model(self.lua(), &lua_value))
                                .or_else(|| self.lua().from_value::<Value>(lua_value).ok())
                            else {
                                self.compound_global_fingerprints.remove(key);
                                continue;
                            };
                            let delta = self
                                .state
                                .get_ref(key)
                                .and_then(|previous| array_item_delta(previous, &value));
                            match &delta {
                                Some(indices) if indices.is_empty() => {}
                                Some(_) => self.state.set_changed(key.clone(), value),
                                None => self.state.set(key.clone(), value),
                            }
                            delta
                        };
                        if self.state.mutation_generation() != generation {
                            record_changed_public_member(
                                &mut self.changed_public_members,
                                &self.template_expression_cache,
                                key,
                            );
                            record_changed_items(&mut self.changed_list_items, key, delta);
                            if let Some(computeds) = &self.computeds {
                                computeds.invalidate_member(key);
                            }
                        }
                        if let Some(fingerprint) = fingerprint
                            && let Some(value) = self.state.variables.get(key)
                            && self.state.get_ref(key).is_some()
                        {
                            self.compound_global_fingerprints.insert(
                                key.clone(),
                                (fingerprint, std::sync::Arc::downgrade(value)),
                            );
                        } else {
                            self.compound_global_fingerprints.remove(key);
                        }
                    }
                }
            }
            for (name, value) in newly_proxyable {
                let _ = self.proxy_scalar_global(&name, value);
            }
            for (name, value) in adopted {
                self.adopt_raw_computed(&name, &value);
            }
            if self
                .pending_assigned_global_keys
                .swap(false, Ordering::AcqRel)
            {
                let assigned_keys = {
                    let mut assigned = self.assigned_global_keys.lock().unwrap();
                    assigned.drain().collect::<Vec<_>>()
                };
                for name in assigned_keys {
                    if name.starts_with("__")
                        || self.builtin_globals.contains(&name)
                        || self
                            .computeds
                            .as_ref()
                            .is_some_and(|computeds| computeds.global(&name).is_some())
                    {
                        continue;
                    }
                    if self.user_global_key_set.contains(&name) {
                        if !self.proxied_scalar_global_keys.contains(&name) {
                            // Raw compound globals were already checked above.
                            continue;
                        }
                        if let Ok(lua_value) = self.env().get::<LuaValue>(name.as_str()) {
                            if matches!(lua_value, LuaValue::Nil) {
                                if self.proxied_scalar_global_keys.contains(&name) {
                                    let _ = self.unproxy_scalar_global(&name, lua_value.clone());
                                }
                                if self.state.remove(&name) {
                                    self.record_member_change(&name, None);
                                }
                            } else if is_proxyable_lua_scalar(&lua_value) {
                                if !self.state.get_ref(&name).is_some_and(|current| {
                                    lua_scalar_matches_json(&lua_value, current)
                                }) && let Ok(value) = self.lua().from_value::<Value>(lua_value)
                                {
                                    self.state.set(name.clone(), value);
                                    self.record_member_change(&name, None);
                                }
                            } else {
                                let value_for_env = lua_value.clone();
                                let _ = self.unproxy_scalar_global(&name, value_for_env);
                                if !matches!(lua_value, LuaValue::Nil | LuaValue::Function(_))
                                    && let Ok(value) = self.lua().from_value::<Value>(lua_value)
                                {
                                    self.state.set(name.clone(), value);
                                    self.record_member_change(&name, None);
                                }
                            }
                        }
                        continue;
                    }
                    self.user_global_key_set.insert(name.clone());
                    self.user_global_keys.push(name.clone());
                    if let Ok(lua_value) = self.env().get::<LuaValue>(name.as_str())
                        && !matches!(lua_value, LuaValue::Nil | LuaValue::Function(_))
                        && let Ok(value) = self.lua().from_value::<Value>(lua_value.clone())
                    {
                        self.state.set(name.clone(), value);
                        self.record_member_change(&name, None);
                        if is_proxyable_lua_scalar(&lua_value) {
                            let _ = self.proxy_scalar_global(&name, lua_value);
                        }
                    }
                }
            }
        }

        self.synchronize_callback_references();
        if self.pending_redraw.swap(false, Ordering::AcqRel) {
            self.invalidate_reactive_effects();
            self.state.dirty = true;
        }
        self.publish_computed_globals();
    }

    /// Register a computed assigned to an existing raw global (a placeholder
    /// declared earlier in the same chunk) so the global reads as its value.
    fn adopt_raw_computed(&mut self, name: &str, value: &LuaValue) -> bool {
        let Some(computeds) = self.computeds.clone() else {
            return false;
        };
        let Some(id) = computeds.handle_id(value) else {
            return false;
        };
        let registered = id.and_then(|id| computeds.register_global(name, id));
        let _ = self.env().raw_set(name, LuaValue::Nil);
        if let Err(error) = registered {
            self.computed_errors.push(ScriptError::LuaError(error.to_string()));
        }
        true
    }

    pub(super) fn sync_side_channels(&mut self) {
        if !self.pending_side_channels.swap(false, Ordering::AcqRel) {
            return;
        }
        {
            let mut published = self.shared_published_events.lock().unwrap();
            if !published.is_empty() {
                self.published_events.extend(published.drain(..));
            }
        }
        {
            let mut diagnostics = self.shared_diagnostics.lock().unwrap();
            if !diagnostics.is_empty() {
                self.diagnostics.extend(diagnostics.drain(..));
            }
        }
        {
            let mut element_actions = self.shared_element_actions.lock().unwrap();
            if !element_actions.is_empty() {
                self.element_actions.extend(element_actions.drain(..));
            }
        }
        let changed_storage_keys = {
            let mut changed = self.changed_storage_keys.lock().unwrap();
            changed.drain().collect::<HashSet<_>>()
        };
        if !changed_storage_keys.is_empty() {
            self.schedule_storage_write();
            let tracked_storage_keys = self.tracked_storage_keys.lock().unwrap();
            if changed_storage_keys
                .iter()
                .any(|key| tracked_storage_keys.contains(key))
            {
                self.state.dirty = true;
                if !self.tracking_effect_members.load(Ordering::Acquire) {
                    self.invalidate_reactive_effects();
                }
            }
        }
        let shared_interface_bindings = self.shared_interface_bindings.lock().unwrap();
        if self.interface_bindings_generation != shared_interface_bindings.generation {
            self.interface_bindings = shared_interface_bindings.bindings.clone();
            self.interface_bindings_generation = shared_interface_bindings.generation;
        }
    }
}

#[test]
fn scalar_record_conversion_matches_luau_serde() {
    let lua = mlua::Lua::new();
    let model = serde_json::json!({"selected": 4, "rows": [{"id": 3, "name": "item"}]});
    let table = lua.to_value(&model).unwrap();
    assert_eq!(record_model(&lua, &table), Some(model));
    for (expr, fast) in [
        ("{rows = {{id = 4}}, selected = 1}", true),
        ("{rows = {{deep = {}}}}", false),
        ("{rows = setmetatable({{}}, {})}", false),
        ("{rows = {1, 2}}", false),
        (
            "{{name = '海', id = 1, ratio = 0.125, active = false}, {}}",
            true,
        ),
        ("{{min = -3, nan = 0/0, inf = math.huge}}", true),
        ("{table.freeze({x = true})}", true),
        ("{{x = {1, 2}}}", false),
        ("{{1, 2}}", false),
        ("{{x = 1}, nil, {x = 2}, {x = 3}}", false),
        ("{{x = string.char(255)}}", false),
        ("{setmetatable({}, {})}", false),
        ("{{[false] = 3}}", false),
    ] {
        let value = lua.load(expr).eval::<LuaValue>().unwrap();
        let actual = record_model(&lua, &value);
        assert_eq!(actual.is_some(), fast, "{expr}");
        if let Some(actual) = actual {
            assert_eq!(actual, lua.from_value::<Value>(value).unwrap(), "{expr}");
        }
    }
}

#[test]
fn sparse_row_conversion_rejects_late_holes_and_dense_changes() {
    let lua = mlua::Lua::new();
    let rows = lua.create_table().unwrap();
    for index in 1..=32 {
        rows.raw_set(index, lua.create_table_from([("id", index)]).unwrap())
            .unwrap();
    }
    let old = scalar_records(&lua, &rows).unwrap();
    let changes = || sparse_record_changes(&lua, &rows, old.as_array().unwrap());
    assert_eq!(changes(), Some(vec![]));
    rows.raw_get::<mlua::Table>(2)
        .unwrap()
        .raw_set("id", 100)
        .unwrap();
    let patches = changes().unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].0, 1);
    assert_eq!(patches[0].1["id"].as_f64(), Some(100.0));
    rows.raw_set(24, LuaValue::Nil).unwrap();
    assert!(changes().is_none());
    rows.raw_set(24, lua.create_table_from([("id", 24)]).unwrap())
        .unwrap();
    for index in 3..=6 {
        rows.raw_get::<mlua::Table>(index)
            .unwrap()
            .raw_set("id", 101)
            .unwrap();
    }
    assert!(changes().is_none());
}

#[test]
fn sparse_row_scan_matches_full_conversion_for_scalar_and_complex_edits() {
    let lua = mlua::Lua::new();
    let rows = lua.create_table().unwrap();
    for index in 1..=16 {
        let row: mlua::Table = lua
            .load(r#"{title = "π\0x", enabled = false, number = -1.25}"#)
            .eval()
            .unwrap();
        rows.raw_set(index, row).unwrap();
    }
    let old = scalar_records(&lua, &rows).unwrap();
    let old = old.as_array().unwrap();
    assert_eq!(sparse_record_changes(&lua, &rows, old), Some(vec![]));
    for source in [
        r#"{title = "π\0y", enabled = false, number = -1.25}"#,
        r#"{title = "π\0x", enabled = true, number = -1.25}"#,
        r#"{title = "π\0x", enabled = false, number = 0/0}"#,
        r#"{title = "π\0x", enabled = false}"#,
        r#"{[""] = "", extra = 1}"#,
    ] {
        let row: mlua::Table = lua.load(source).eval().unwrap();
        rows.raw_set(16, row).unwrap();
        let full = scalar_records(&lua, &rows).unwrap();
        assert_eq!(
            sparse_record_changes(&lua, &rows, old),
            Some(vec![(15, full[15].clone())])
        );
    }
    for source in [
        r#"{title = string.char(255)}"#,
        r#"{[string.char(255)] = 1}"#,
        r#"{[false] = 1}"#,
        r#"{["$serde_json::x"] = 1}"#,
        r#"{nested = {}}"#,
        r#"setmetatable({}, {})"#,
    ] {
        let row: mlua::Table = lua.load(source).eval().unwrap();
        rows.raw_set(16, row).unwrap();
        assert!(sparse_record_changes(&lua, &rows, old).is_none());
    }
}

#[test]
fn resized_records_require_an_ordered_subset_and_validate_insertions() {
    let lua = mlua::Lua::new();
    let rows = lua.create_table().unwrap();
    for index in 1..=20 {
        rows.raw_set(index, lua.create_table_from([("id", index)]).unwrap())
            .unwrap();
    }
    let old = scalar_records(&lua, &rows).unwrap();
    let old = old.as_array().unwrap();
    let prefix = &old[..16];
    let (expanded, moves) = resized_records(&lua, &rows, prefix).unwrap();
    assert_eq!(moves.len(), 16);
    assert_eq!(&expanded[16..], &old[16..]);
    rows.raw_set(
        20,
        lua.create_table_from([("nested", lua.create_table().unwrap())])
            .unwrap(),
    )
    .unwrap();
    assert!(resized_records(&lua, &rows, prefix).is_none());
    rows.raw_set(20, LuaValue::Nil).unwrap();
    let first = rows.raw_get::<mlua::Table>(1).unwrap();
    rows.raw_set(1, rows.raw_get::<mlua::Table>(2).unwrap())
        .unwrap();
    rows.raw_set(2, first).unwrap();
    assert!(resized_records(&lua, &rows, old).is_none());
    rows.raw_set(2, LuaValue::Nil).unwrap();
    assert!(resized_records(&lua, &rows, old).is_none());
}

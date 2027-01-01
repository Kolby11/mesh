use super::super::lookup::{lua_err, map_lua_error};
use super::*;
use crate::ScriptError;
use mlua::{Function, RegistryKey, Table, Value as LuaValue};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

const MAX_EFFECTS: usize = 128;
const MAX_SETTLE_ROUNDS: usize = 8;

#[derive(Debug, Default)]
pub(super) struct EffectQueue {
    next_id: u64,
    active: usize,
    disposing: bool,
    entries: BTreeMap<u64, ReactiveEffect>,
}

#[derive(Debug)]
struct ReactiveEffect {
    callback: RegistryKey,
    cleanup: Arc<Mutex<Option<RegistryKey>>>,
    cancelled: Arc<AtomicBool>,
    inputs: Option<EffectInputs>,
}

#[derive(Debug)]
struct EffectInputs {
    generation: u64,
    revision: u64,
    public: HashMap<String, Option<Arc<serde_json::Value>>>,
    /// Table globals the effect did not read by name, with the Lua table each
    /// held. The effect can still reach such a table through a reference
    /// taken earlier, so an in-place change re-runs it; a replaced table is
    /// one no earlier reference points at.
    aliased: HashMap<String, (usize, Option<Arc<serde_json::Value>>)>,
    services: HashMap<String, (Option<Arc<serde_json::Value>>, HashSet<String>)>,
    /// Computeds the effect called, with the version each held.
    computeds: HashMap<u64, u64>,
    clock_second: Option<i64>,
    clock_minute: Option<i64>,
}

impl ScriptContext {
    pub(super) fn install_effect_api(&mut self, globals: &Table) -> Result<(), ScriptError> {
        let queue = Arc::clone(&self.effects);
        let budget = self.budget.clone();
        let realm_budget = self.realm_policy.budget();
        globals
            .set(
                "effect",
                self.lua()
                    .create_function(move |lua, callback: Function| {
                        let cleanup = Arc::new(Mutex::new(None::<RegistryKey>));
                        let cancelled = Arc::new(AtomicBool::new(false));
                        let mut queue = queue.lock().unwrap();
                        if queue.disposing {
                            return Err(mlua::Error::runtime(
                                "cannot register an effect during teardown",
                            ));
                        }
                        if queue.entries.len() + queue.active >= MAX_EFFECTS {
                            return Err(mlua::Error::runtime(
                                "too many reactive effects (limit 128)",
                            ));
                        }
                        queue.next_id += 1;
                        let id = queue.next_id;
                        queue.entries.insert(
                            id,
                            ReactiveEffect {
                                callback: lua.create_registry_value(callback)?,
                                cleanup: Arc::clone(&cleanup),
                                cancelled: Arc::clone(&cancelled),
                                inputs: None,
                            },
                        );
                        drop(queue);
                        let handle = lua.create_table()?;
                        let cancel_budget = budget.clone();
                        let cancel_realm_budget = realm_budget.clone();
                        handle.set(
                            "cancel",
                            lua.create_function(move |lua, _: mlua::MultiValue| {
                                if cancelled.swap(true, Ordering::AcqRel) {
                                    return Ok(false);
                                }
                                let previous = cleanup.lock().unwrap().take();
                                if let Some(key) = previous {
                                    let guard = cancel_budget
                                        .begin_context_callback(&cancel_realm_budget, lua);
                                    lua.registry_value::<Function>(&key)?.call::<()>(())?;
                                    guard.finish().map_err(mlua::Error::external)?;
                                }
                                Ok(true)
                            })?,
                        )?;
                        Ok(handle)
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)?;

        let effect_member_reads = Arc::clone(&self.effect_member_reads);
        let tracking_effect_members = Arc::clone(&self.tracking_effect_members);
        let tracking_storage_reads = Arc::clone(&self.tracking_storage_reads);
        let tracked_service_fields = Arc::clone(&self.tracked_service_fields);
        let clock_reads = Arc::clone(&self.clock_reads);
        let computeds = self.computeds.clone();
        globals
            .set(
                "untrack",
                self.lua()
                    .create_function(move |_, callback: Function| {
                        let outer_reads = effect_member_reads.lock().unwrap().take();
                        let outer_tracking =
                            tracking_effect_members.swap(false, Ordering::AcqRel);
                        let outer_storage =
                            tracking_storage_reads.swap(false, Ordering::AcqRel);
                        let previous_services =
                            std::mem::take(&mut *tracked_service_fields.lock().unwrap());
                        let previous_clock = clock_reads.lock().unwrap().take();
                        if let Some(computeds) = &computeds {
                            computeds.push_frame();
                        }
                        let result = callback.call::<mlua::MultiValue>(());
                        if let Some(computeds) = &computeds {
                            let _ = computeds.pop_frame();
                        }
                        *clock_reads.lock().unwrap() = previous_clock;
                        *tracked_service_fields.lock().unwrap() = previous_services;
                        tracking_storage_reads.store(outer_storage, Ordering::Release);
                        tracking_effect_members.store(outer_tracking, Ordering::Release);
                        *effect_member_reads.lock().unwrap() = outer_reads;
                        result
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)
    }

    /// Whether this context has effects or computeds to settle.
    pub fn has_reactive_effects(&self) -> bool {
        !self.effects.lock().unwrap().entries.is_empty() || self.has_computeds()
    }

    pub fn invalidate_reactive_effects(&self) {
        self.effect_revision.fetch_add(1, Ordering::Release);
    }

    pub fn reactive_effects_need_run(&self) -> bool {
        self.computed_globals_stale()
            || self
                .effects
                .lock()
                .unwrap()
                .entries
                .values()
                .any(|effect| self.effect_due(effect, false))
    }

    pub(super) fn effect_clock_boundary_ms(&self) -> Option<u64> {
        let effects = self.effects.lock().unwrap();
        let mut earliest: Option<u64> = None;
        for effect in effects.entries.values() {
            if effect.cancelled.load(Ordering::Acquire) {
                continue;
            }
            if let Some(inputs) = &effect.inputs {
                if let Some(sec) = inputs.clock_second {
                    let next = (sec.max(0) as u64).saturating_add(1).saturating_mul(1_000);
                    earliest = Some(earliest.map_or(next, |e| e.min(next)));
                }
                if let Some(min) = inputs.clock_minute {
                    let next = (min.max(0) as u64).saturating_add(60).saturating_mul(1_000);
                    earliest = Some(earliest.map_or(next, |e| e.min(next)));
                }
            }
        }
        earliest
    }

    fn effect_inputs(
        &self,
        reads: HashMap<String, HashSet<String>>,
        members: HashSet<String>,
        computeds: HashMap<u64, u64>,
        (clock_second_read, clock_minute_read): (bool, bool),
    ) -> EffectInputs {
        let aliased = self
            .user_global_keys
            .iter()
            .filter(|key| {
                !self.proxied_scalar_global_keys.contains(*key) && !members.contains(*key)
            })
            .map(|key| {
                let value = self.state.variables.get(key).cloned();
                (key.clone(), (self.global_table_identity(key), value))
            })
            .collect();
        let services = self.service_context_state.lock().unwrap();
        if clock_second_read || clock_minute_read {
            super::tasks::schedule_changed();
        }
        EffectInputs {
            aliased,
            computeds,
            clock_second: clock_second_read.then(super::helpers::current_unix_second),
            clock_minute: clock_minute_read.then(super::helpers::current_unix_minute),
            generation: self.state.mutation_generation(),
            revision: self.effect_revision.load(Ordering::Acquire),
            public: members
                .into_iter()
                .map(|key| {
                    let value = self.state.variables.get(&key).cloned();
                    (key, value)
                })
                .collect(),
            services: reads
                .into_iter()
                .map(|(name, fields)| {
                    let payload = services.payload(&name);
                    (name, (payload, fields))
                })
                .collect(),
        }
    }

    /// Move every compound global behind the environment's `__index`, so the
    /// running effect's reads of them are recorded like scalar reads. A raw
    /// key in `_ENV` is read without any metamethod, which is why they are
    /// otherwise invisible. The first read or write of a moved name returns
    /// it to `_ENV`; [`Self::restore_compound_globals`] returns the rest.
    fn observe_compound_global_reads(&mut self) {
        let Some(observed) = self.observed_compound_globals.clone() else {
            return;
        };
        let compound = |key: &&String| !self.proxied_scalar_global_keys.contains(*key);
        let current = self
            .compound_global_names
            .as_ref()
            .is_some_and(|(cached, _)| {
                cached.iter().eq(self
                    .user_global_keys
                    .iter()
                    .filter(compound)
                    .map(String::as_str)
                    .chain(["props", "settings"])
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|s| s))
            });
        if !current {
            let cached: Vec<String> = self
                .user_global_keys
                .iter()
                .filter(compound)
                .cloned()
                .chain(["props".to_string(), "settings".to_string()])
                .collect();
            let Ok(table) = self
                .lua()
                .create_sequence_from(cached.iter().map(String::as_str))
            else {
                return;
            };
            self.compound_global_names = Some((cached, table));
        }
        let Some((_, names)) = self.compound_global_names.as_ref() else {
            return;
        };
        // SAFETY: slots 1–3 hold `_ENV`, the observed table and the name
        // array. Each iteration pushes at most three values above them and
        // truncates back to slot 3. Raw access runs no metamethods.
        let _ = unsafe {
            self.lua()
                .exec_raw::<()>((self.env().clone(), observed, names.clone()), |state| {
                    use mlua::ffi;
                    if ffi::lua_checkstack(state, 4) == 0 {
                        return;
                    }
                    for index in 1..=ffi::lua_objlen(state, 3) {
                        ffi::lua_rawgeti(state, 3, index as ffi::lua_Integer);
                        ffi::lua_pushvalue(state, 4);
                        if ffi::lua_rawget(state, 1) != ffi::LUA_TNIL {
                            ffi::lua_pushvalue(state, 4);
                            ffi::lua_insert(state, -2);
                            ffi::lua_rawset(state, 2);
                            ffi::lua_pushnil(state);
                            ffi::lua_rawset(state, 1);
                        }
                        ffi::lua_settop(state, 3);
                    }
                    ffi::lua_settop(state, 0);
                })
        };
    }

    /// Return the moved globals the effect neither read nor assigned to `_ENV`.
    fn restore_compound_globals(&self) {
        let Some(observed) = self.observed_compound_globals.as_ref() else {
            return;
        };
        // SAFETY: slots 1–2 hold `_ENV` and the observed table. `lua_next`
        // leaves the key at slot 3 and the value at slot 4; the raw set on
        // `_ENV` consumes a copy of the key and the value. Assigning existing
        // fields during traversal is permitted.
        let _ = unsafe {
            self.lua()
                .exec_raw::<()>((self.env().clone(), observed.clone()), |state| {
                    use mlua::ffi;
                    if ffi::lua_checkstack(state, 4) == 0 {
                        return;
                    }
                    ffi::lua_pushnil(state);
                    while ffi::lua_next(state, 2) != 0 {
                        ffi::lua_pushvalue(state, 3);
                        ffi::lua_insert(state, 4);
                        ffi::lua_rawset(state, 1);
                    }
                    ffi::lua_cleartable(state, 2);
                    ffi::lua_settop(state, 0);
                })
        };
    }

    /// The address of the Lua table a global holds; zero for anything else.
    fn global_table_identity(&self, key: &str) -> usize {
        match self.env().raw_get::<LuaValue>(key) {
            Ok(LuaValue::Table(table)) => table.to_pointer() as usize,
            _ => 0,
        }
    }

    /// Whether the script or its host changed member `key` since an effect
    /// recorded `previous`.
    ///
    /// The host also stores each service's payload in the state under the
    /// service's name, where the next state sync replaces it with the script's
    /// own value of that name (often the interface proxy it was imported as).
    /// Counting that copy would re-run whichever effect is checked first after
    /// a service update, even for fields it does not read.
    fn member_input_changed(&self, key: &str, previous: Option<&Arc<serde_json::Value>>) -> bool {
        let next = self.state.variables.get(key);
        let changed = match (previous, next) {
            (Some(previous), Some(next)) => {
                !Arc::ptr_eq(previous, next)
                    && !super::super::state::reactive_values_equal(previous, next)
            }
            (None, None) => false,
            _ => true,
        };
        changed
            && (key == "settings"
                || !next.is_some_and(|next| {
                    self.service_context_state
                        .lock()
                        .unwrap()
                        .payload(key)
                        .is_some_and(|payload| Arc::ptr_eq(&payload, next) || payload == *next)
                }))
    }

    /// Whether an effect must run. With `evaluate`, stale computeds it read
    /// are evaluated first, so only a changed value counts; without, any
    /// possibly stale computed does.
    fn effect_due(&self, effect: &ReactiveEffect, evaluate: bool) -> bool {
        if effect.cancelled.load(Ordering::Acquire) {
            return false;
        }
        let Some(inputs) = &effect.inputs else {
            return true;
        };
        if inputs.revision != self.effect_revision.load(Ordering::Acquire) {
            return true;
        }
        if inputs
            .clock_second
            .is_some_and(|prev| prev != super::helpers::current_unix_second())
            || inputs
                .clock_minute
                .is_some_and(|prev| prev != super::helpers::current_unix_minute())
        {
            return true;
        }
        if let Some(computeds) = &self.computeds
            && inputs.computeds.iter().any(|(id, version)| {
                if evaluate {
                    let _ = computeds.refresh(self.lua(), *id);
                    computeds.version(*id) != Some(*version)
                } else {
                    computeds.changed_since(*id, *version)
                }
            })
        {
            return true;
        }
        if inputs.generation != self.state.mutation_generation()
            && inputs
                .public
                .iter()
                .any(|(key, previous)| self.member_input_changed(key, previous.as_ref()))
        {
            return true;
        }
        if inputs.generation != self.state.mutation_generation()
            && inputs.aliased.iter().any(|(key, (identity, previous))| {
                *identity != 0
                    && self.global_table_identity(key) == *identity
                    && self.member_input_changed(key, previous.as_ref())
            })
        {
            return true;
        }
        let services = self.service_context_state.lock().unwrap();
        inputs.services.iter().any(|(name, (previous, fields))| {
            let next = services.payload(name);
            if let (Some(previous), Some(next)) = (previous, &next)
                && Arc::ptr_eq(previous, next)
            {
                return false;
            }
            fields.iter().any(|field| {
                previous.as_ref().and_then(|value| value.get(field))
                    != next.as_ref().and_then(|value| value.get(field))
            })
        })
    }

    /// Run effects whose observed service fields or component inputs changed.
    /// Each resumption has a script budget. Cleanup runs before replacement;
    /// independent effects continue after a callback failure.
    pub fn run_reactive_effects(&mut self) -> Vec<ScriptError> {
        if !self.has_reactive_effects() {
            return Vec::new();
        }
        if let Err(error) = self.ensure_initialized() {
            return vec![error];
        }
        self.publish_computed_globals();
        let mut errors = self.settle_effects();
        errors.extend(self.take_computed_errors());
        errors
    }

    fn settle_effects(&mut self) -> Vec<ScriptError> {
        let mut errors = Vec::new();
        for _ in 0..MAX_SETTLE_ROUNDS {
            let mut entries = {
                let mut queue = self.effects.lock().unwrap();
                let entries = std::mem::take(&mut queue.entries);
                queue.active = entries.len();
                entries
            };
            let mut ran = false;
            for effect in entries.values_mut() {
                if !self.effect_due(effect, true) {
                    if let Some(inputs) = &mut effect.inputs {
                        inputs.generation = self.state.mutation_generation();
                        let services = self.service_context_state.lock().unwrap();
                        for (service, (snapshot, _)) in &mut inputs.services {
                            *snapshot = services.payload(service);
                        }
                    }
                    continue;
                }
                ran = true;
                // The input comparison is complete. Release old table snapshots
                // before cleanup and the callback synchronize their writes.
                effect.inputs = None;
                let previous = effect.cleanup.lock().unwrap().take();
                if let Some(key) = previous {
                    let guard = self.begin_callback();
                    let cleanup_result = self
                        .lua()
                        .registry_value::<Function>(&key)
                        .and_then(|cleanup| cleanup.call::<()>(()))
                        .map_err(map_lua_error);
                    if let Err(error) = cleanup_result
                        .and_then(|()| guard.finish().map_err(ScriptError::ResourceLimit))
                    {
                        errors.push(error);
                    }
                }
                let previous_reads =
                    std::mem::take(&mut *self.tracked_service_fields.lock().unwrap());
                *self.effect_member_reads.lock().unwrap() = Some(HashSet::new());
                *self.clock_reads.lock().unwrap() = Some((false, false));
                self.tracking_effect_members.store(true, Ordering::Release);
                self.tracking_storage_reads.store(true, Ordering::Release);
                self.observe_compound_global_reads();
                if let Some(computeds) = &self.computeds {
                    computeds.push_frame();
                }
                let result = (|| {
                    let guard = self.begin_callback();
                    let callback: Function = self
                        .lua()
                        .registry_value(&effect.callback)
                        .map_err(lua_err)?;
                    let value = callback
                        .call::<LuaValue>(self.current_self_table()?)
                        .map_err(map_lua_error)?;
                    guard.finish().map_err(ScriptError::ResourceLimit)?;
                    Ok(value)
                })();
                let computed_reads = self
                    .computeds
                    .as_ref()
                    .map(|computeds| computeds.pop_frame())
                    .unwrap_or_default();
                self.restore_compound_globals();
                self.tracking_storage_reads.store(false, Ordering::Release);
                let members = self
                    .effect_member_reads
                    .lock()
                    .unwrap()
                    .take()
                    .unwrap_or_default();
                let clock_reads = self.clock_reads.lock().unwrap().take().unwrap_or_default();
                let reads = self.finish_service_reads(previous_reads);
                self.sync_state_from_lua();
                self.sync_side_channels();
                self.tracking_effect_members.store(false, Ordering::Release);
                effect.inputs = Some(self.effect_inputs(reads, members, computed_reads, clock_reads));
                match result {
                    Ok(LuaValue::Function(cleanup)) if effect.cancelled.load(Ordering::Acquire) => {
                        let guard = self.begin_callback();
                        let cleanup_result = cleanup.call::<()>(()).map_err(map_lua_error);
                        if let Err(error) = cleanup_result
                            .and_then(|()| guard.finish().map_err(ScriptError::ResourceLimit))
                        {
                            errors.push(error);
                        }
                        self.sync_state_from_lua();
                        self.sync_side_channels();
                    }
                    Ok(LuaValue::Function(cleanup)) => {
                        match self.lua().create_registry_value(cleanup) {
                            Ok(key) => *effect.cleanup.lock().unwrap() = Some(key),
                            Err(error) => errors.push(lua_err(error)),
                        }
                    }
                    Ok(LuaValue::Nil) => {}
                    Ok(_) => errors.push(ScriptError::LuaError(
                        "effect must return a cleanup function or nil".into(),
                    )),
                    Err(error) => errors.push(error),
                }
            }
            entries.retain(|_, effect| !effect.cancelled.load(Ordering::Acquire));
            let mut queue = self.effects.lock().unwrap();
            queue.active = 0;
            queue.entries.extend(entries);
            if !ran {
                return errors;
            }
        }
        if self
            .effects
            .lock()
            .unwrap()
            .entries
            .values()
            .any(|effect| self.effect_due(effect, true))
        {
            errors.push(ScriptError::LuaError(
                "reactive effects did not settle within eight rounds".into(),
            ));
        }
        errors
    }

    pub(super) fn clear_reactive_effects(&mut self) {
        let entries = std::mem::take(&mut self.effects.lock().unwrap().entries);
        if entries.is_empty() {
            return;
        }
        self.effects.lock().unwrap().disposing = true;
        for effect in entries.into_values() {
            effect.cancelled.store(true, Ordering::Release);
            let cleanup = effect.cleanup.lock().unwrap().take();
            if let Some(key) = cleanup
                && self.vm.is_some()
            {
                let guard = self.begin_callback();
                if let Err(error) = self
                    .lua()
                    .registry_value::<Function>(&key)
                    .and_then(|cleanup| cleanup.call::<()>(()))
                {
                    tracing::warn!(module = %self.module_id, %error, "reactive effect cleanup failed");
                } else if let Err(limit) = guard.finish() {
                    tracing::warn!(module = %self.module_id, error = %limit, "reactive effect cleanup exceeded budget");
                }
            }
        }
        {
            let mut queue = self.effects.lock().unwrap();
            queue.entries.clear();
            queue.active = 0;
            queue.disposing = false;
        }
        if self.vm.is_some() && self.env_table.is_some() {
            self.sync_state_from_lua();
            self.sync_side_channels();
        }
    }
}

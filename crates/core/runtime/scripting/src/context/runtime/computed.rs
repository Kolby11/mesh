//! `computed(fn)`: cached derived values for frontend Luau
//! (docs/spec/03-components.md §1, docs/frontend/mesh-syntax.md).
//!
//! Evaluation is pull-based. A computed runs when it is read and is stale:
//! never evaluated, a global it read by name was written, a service field it
//! read changed, the effect revision moved (locale, storage, redraw), or a
//! computed it read now holds a different value. A recomputation whose result
//! equals the previous one as data keeps the previous value and version, so
//! its readers stay valid.

use super::super::lookup::{lua_err, map_lua_error};
use super::super::state::{ServiceContextState, reactive_values_equal};
use super::sync::{
    array_item_delta, record_changed_items, record_changed_public_member, table_data_from_previous,
};
use super::*;
use crate::ScriptError;
use mesh_core_elements::VariableStore;
use crate::policy::ResourceBudget;
use mlua::{
    Function, Lua, MetaMethod, RegistryKey, Table, UserData, UserDataMethods,
    Value as LuaValue,
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

const MAX_COMPUTEDS: usize = 256;

#[derive(Debug, Default)]
struct ComputedGraph {
    next_id: u64,
    nodes: HashMap<u64, ComputedNode>,
    /// Global name → computeds that read it by name.
    readers: HashMap<String, HashSet<u64>>,
    /// Globals that hold a computed, so they read as its value.
    globals: BTreeMap<String, u64>,
    /// Computeds being evaluated, innermost last.
    computing: Vec<u64>,
    /// Per running computed or effect, the computeds it read and the
    /// version each held.
    frames: Vec<HashMap<u64, u64>>,
}

#[derive(Debug)]
struct ComputedNode {
    callback: RegistryKey,
    label: String,
    value: Option<RegistryKey>,
    /// The value as data, when it converts; equality and publication use it.
    data: Option<Arc<Value>>,
    dirty: bool,
    version: u64,
    error: Option<ScriptError>,
    members: HashSet<String>,
    services: HashMap<String, (Option<Arc<Value>>, HashSet<String>)>,
    revision: u64,
    sources: HashMap<u64, u64>,
    clock_second: Option<i64>,
    clock_minute: Option<i64>,
    /// The version last published to the component state, for globals.
    published: Option<u64>,
}

/// Shared by the context, its environment metamethods and every handle.
#[derive(Clone)]
pub(super) struct Computeds {
    graph: Arc<Mutex<ComputedGraph>>,
    has_globals: Arc<AtomicBool>,
    env: Table,
    observed: Table,
    builtins: Arc<Mutex<Arc<HashSet<String>>>>,
    member_reads: Arc<Mutex<Option<HashSet<String>>>>,
    tracking_members: Arc<AtomicBool>,
    tracking_storage: Arc<AtomicBool>,
    service_reads: Arc<Mutex<HashMap<String, HashSet<String>>>>,
    clock_reads: Arc<Mutex<Option<(bool, bool)>>>,
    services: Arc<Mutex<ServiceContextState>>,
    revision: Arc<AtomicU64>,
    budget: ResourceBudget,
    realm_budget: ResourceBudget,
}

impl std::fmt::Debug for Computeds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Computeds")
            .field("graph", &self.graph)
            .finish_non_exhaustive()
    }
}

/// What `computed(fn)` returns. Calling it reads the value.
pub(super) struct ComputedHandle {
    id: u64,
    owner: std::sync::Weak<Computeds>,
}

impl ComputedHandle {
    fn owner(&self) -> mlua::Result<Arc<Computeds>> {
        self.owner.upgrade().ok_or_else(|| {
            mlua::Error::runtime("this computed belongs to a component that has unmounted")
        })
    }
}

impl UserData for ComputedHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Call, |lua, this, _: mlua::MultiValue| {
            this.owner()?.read(lua, this.id)
        });
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(format!("computed {}", this.owner()?.label(this.id)))
        });
    }
}

impl ScriptContext {
    pub(super) fn new_computeds(&self, env: &Table, observed: &Table) -> Computeds {
        Computeds {
            graph: Arc::default(),
            has_globals: Arc::default(),
            env: env.clone(),
            observed: observed.clone(),
            builtins: Arc::default(),
            member_reads: Arc::clone(&self.effect_member_reads),
            tracking_members: Arc::clone(&self.tracking_effect_members),
            tracking_storage: Arc::clone(&self.tracking_storage_reads),
            service_reads: Arc::clone(&self.tracked_service_fields),
            clock_reads: Arc::clone(&self.clock_reads),
            services: Arc::clone(&self.service_context_state),
            revision: Arc::clone(&self.effect_revision),
            budget: self.budget.clone(),
            realm_budget: self.realm_policy.budget(),
        }
    }

    pub(super) fn install_computed_api(&mut self, globals: &Table) -> Result<(), ScriptError> {
        let computeds = Arc::downgrade(self.computeds.as_ref().expect("computeds installed"));
        globals
            .set(
                "computed",
                self.lua()
                    .create_function(move |lua, callback: Function| {
                        computeds.upgrade()
                            .ok_or_else(|| mlua::Error::runtime("computed owner has unmounted"))?
                            .create(lua, callback)
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)
    }

    pub(super) fn install_collection_api(&self, mesh: &Table) -> mlua::Result<()> {
        // The loader retains mesh through native references. A strong owner
        // here would keep its entire _ENV alive through that chain.
        let computeds = Arc::downgrade(self.computeds.as_ref().expect("computeds installed"));
        let create = self.lua().create_function(move |lua, callback: Function| {
            let computeds = computeds.upgrade()
                .ok_or_else(|| mlua::Error::runtime("collection owner has unmounted"))?;
            let handle = computeds.create(lua, callback)?;
            let id = handle.id;
            let graph = Arc::clone(&computeds.graph);
            let invalidate = lua.create_function(move |_, ()| {
                let mut graph = graph.lock().unwrap();
                if !graph.computing.is_empty() {
                    return Err(mlua::Error::runtime("cannot edit a collection inside computed"));
                }
                let node = graph.nodes.get_mut(&id).ok_or_else(|| {
                    mlua::Error::runtime("this collection belongs to a reloaded component")
                })?;
                node.dirty = true;
                Ok(())
            })?;
            Ok((handle, invalidate))
        })?;
        let collection = crate::policy::load_cached(self.lua(), include_str!("collection.luau"))
            .set_name("=mesh.collection")
            .call::<Function>(create)?;
        mesh.set("collection", collection)
    }

    /// Publish each computed global whose value changed since it was last
    /// published, as an ordinary state write. Failures are kept for the next
    /// [`Self::run_reactive_effects`] to report.
    pub(super) fn publish_computed_globals(&mut self) {
        let Some(computeds) = self.computeds.clone() else {
            return;
        };
        if !computeds.has_globals.load(Ordering::Acquire) {
            return;
        }
        let globals: Vec<(String, u64)> = {
            let graph = computeds.graph.lock().unwrap();
            graph
                .globals
                .iter()
                .map(|(name, id)| (name.clone(), *id))
                .collect()
        };
        for (name, id) in globals {
            if !self.computed_global_names.contains(&name) {
                // A placeholder assigned before the computed is no longer a
                // plain global.
                self.user_global_keys.retain(|key| key != &name);
                self.proxied_scalar_global_keys.remove(&name);
                self.compound_global_fingerprints.remove(&name);
                self.user_global_key_set.insert(name.clone());
                self.computed_global_names.insert(name.clone());
            }
            if let Err(error) = computeds.refresh(self.lua(), id) {
                self.computed_errors.push(error);
                continue;
            }
            let (version, data, error, is_nil) = {
                let graph = computeds.graph.lock().unwrap();
                let Some(node) = graph.nodes.get(&id) else {
                    continue;
                };
                if node.published == Some(node.version) {
                    continue;
                }
                let is_nil = node
                    .value
                    .as_ref()
                    .and_then(|key| self.lua().registry_value::<LuaValue>(key).ok())
                    .is_none_or(|value| value.is_nil());
                (node.version, node.data.clone(), node.error.clone(), is_nil)
            };
            computeds.mark_published(id, version);
            if let Some(error) = error {
                self.computed_errors.push(error);
                continue;
            }
            let generation = self.state.mutation_generation();
            let delta = match data {
                Some(value) => {
                    let delta = self
                        .state
                        .get_ref(&name)
                        .and_then(|previous| array_item_delta(previous, &value));
                    match &delta {
                        Some(indices) if indices.is_empty() => {}
                        _ => self.state.set_shared(name.clone(), value),
                    }
                    delta
                }
                None if is_nil => {
                    self.state.remove(&name);
                    None
                }
                None => {
                    self.computed_errors.push(ScriptError::LuaError(format!(
                        "computed {name} must return data (strings, numbers, booleans and \
                         tables of them) because templates read it; keep a computed that \
                         returns functions in a local"
                    )));
                    continue;
                }
            };
            if self.state.mutation_generation() != generation {
                record_changed_public_member(
                    &mut self.changed_public_members,
                    &self.template_expression_cache,
                    &name,
                );
                record_changed_items(&mut self.changed_list_items, &name, delta);
            }
        }
    }

    /// Mark the computeds that read `name` by name for re-evaluation. Proxied
    /// scalar writes already did this in `__newindex`.
    pub(super) fn invalidate_computed_readers(&self, name: &str) {
        if self.proxied_scalar_global_keys.contains(name) {
            return;
        }
        if let Some(computeds) = &self.computeds {
            computeds.invalidate_member(name);
        }
    }

    pub(super) fn take_computed_errors(&mut self) -> Vec<ScriptError> {
        std::mem::take(&mut self.computed_errors)
    }

    pub(super) fn has_computeds(&self) -> bool {
        self.computeds.as_deref().is_some_and(Computeds::is_active) || !self.computed_errors.is_empty()
    }

    pub(super) fn computed_globals_stale(&self) -> bool {
        self.computeds
            .as_deref()
            .is_some_and(Computeds::globals_unpublished)
    }

    pub(super) fn clear_computeds(&mut self) {
        if let Some(computeds) = &self.computeds {
            computeds.clear();
        }
        self.computed_global_names.clear();
        self.computed_errors.clear();
    }
}

impl Computeds {
    fn create(self: &Arc<Self>, lua: &Lua, callback: Function) -> mlua::Result<ComputedHandle> {
        let info = callback.info();
        let label = match (info.short_src, info.line_defined) {
            (Some(source), Some(line)) => format!("at {source}:{line}"),
            _ => "(anonymous)".to_owned(),
        };
        let mut graph = self.graph.lock().unwrap();
        if graph.nodes.len() >= MAX_COMPUTEDS {
            return Err(mlua::Error::runtime("too many computed values (limit 256)"));
        }
        graph.next_id += 1;
        let id = graph.next_id;
        graph.nodes.insert(
            id,
            ComputedNode {
                callback: lua.create_registry_value(callback)?,
                label,
                value: None,
                data: None,
                dirty: true,
                version: 0,
                error: None,
                members: HashSet::new(),
                services: HashMap::new(),
                revision: 0,
                sources: HashMap::new(),
                clock_second: None,
                clock_minute: None,
                published: None,
            },
        );
        Ok(ComputedHandle {
            id,
            owner: Arc::downgrade(self),
        })
    }

    pub(super) fn set_builtins(&self, builtins: &HashSet<String>) {
        *self.builtins.lock().unwrap() = Arc::new(builtins.clone());
    }

    fn is_active(&self) -> bool {
        !self.graph.lock().unwrap().nodes.is_empty()
    }

    fn label(&self, id: u64) -> String {
        self.graph
            .lock()
            .unwrap()
            .nodes
            .get(&id)
            .map_or_else(String::new, |node| node.label.clone())
    }

    fn mark_published(&self, id: u64, version: u64) {
        if let Some(node) = self.graph.lock().unwrap().nodes.get_mut(&id) {
            node.published = Some(version);
        }
    }

    fn clear(&self) {
        let mut graph = self.graph.lock().unwrap();
        graph.nodes.clear();
        graph.readers.clear();
        graph.globals.clear();
        graph.computing.clear();
        graph.frames.clear();
        self.has_globals.store(false, Ordering::Release);
    }

    /// The computed a global holds, if any.
    pub(super) fn global(&self, name: &str) -> Option<u64> {
        if !self.has_globals.load(Ordering::Acquire) {
            return None;
        }
        self.graph.lock().unwrap().globals.get(name).copied()
    }

    /// The id of `value` when it is a handle this component created.
    pub(super) fn handle_id(&self, value: &LuaValue) -> Option<mlua::Result<u64>> {
        let handle = value.as_userdata()?.borrow::<ComputedHandle>().ok()?;
        let local = handle.owner.upgrade().is_some_and(|owner| Arc::ptr_eq(&owner.graph, &self.graph));
        Some(if local {
            Ok(handle.id)
        } else {
            Err(mlua::Error::runtime(
                "a computed can only be stored in a global of the component that created it",
            ))
        })
    }

    /// Make global `name` read as computed `id`.
    pub(super) fn register_global(&self, name: &str, id: u64) -> mlua::Result<()> {
        let mut graph = self.graph.lock().unwrap();
        if let Some(existing) = graph.globals.get(name)
            && *existing != id
        {
            return Err(assignment_error(name));
        }
        graph.globals.insert(name.to_owned(), id);
        if let Some(node) = graph.nodes.get_mut(&id) {
            node.label = name.to_owned();
        }
        self.has_globals.store(true, Ordering::Release);
        Ok(())
    }

    /// The error for a write to a global that holds a computed.
    pub(super) fn check_write(&self, name: &str) -> mlua::Result<()> {
        match self.global(name) {
            Some(_) => Err(assignment_error(name)),
            None => Ok(()),
        }
    }

    pub(super) fn invalidate_member(&self, name: &str) {
        let mut graph = self.graph.lock().unwrap();
        let Some(readers) = graph.readers.get(name) else {
            return;
        };
        let readers: Vec<u64> = readers.iter().copied().collect();
        for id in readers {
            if let Some(node) = graph.nodes.get_mut(&id) {
                node.dirty = true;
            }
        }
    }

    pub(super) fn push_frame(&self) {
        self.graph.lock().unwrap().frames.push(HashMap::new());
    }

    pub(super) fn pop_frame(&self) -> HashMap<u64, u64> {
        self.graph.lock().unwrap().frames.pop().unwrap_or_default()
    }

    pub(super) fn next_clock_boundary_ms(&self) -> Option<u64> {
        let graph = self.graph.lock().unwrap();
        let mut earliest: Option<u64> = None;
        for node in graph.nodes.values() {
            if let Some(sec) = node.clock_second {
                let next = (sec.max(0) as u64).saturating_add(1).saturating_mul(1_000);
                earliest = Some(earliest.map_or(next, |e| e.min(next)));
            }
            if let Some(min) = node.clock_minute {
                let next = (min.max(0) as u64).saturating_add(60).saturating_mul(1_000);
                earliest = Some(earliest.map_or(next, |e| e.min(next)));
            }
        }
        earliest
    }

    pub(super) fn version(&self, id: u64) -> Option<u64> {
        self.graph
            .lock()
            .unwrap()
            .nodes
            .get(&id)
            .map(|node| node.version)
    }

    /// Read computed `id` for Luau: evaluate it if stale, record the read for
    /// the running computed or effect, and raise its error if it failed.
    pub(super) fn read(&self, lua: &Lua, id: u64) -> mlua::Result<LuaValue> {
        self.refresh(lua, id).map_err(mlua::Error::external)?;
        let graph = &mut *self.graph.lock().unwrap();
        let Some(node) = graph.nodes.get(&id) else {
            return Err(mlua::Error::runtime(
                "this computed belongs to a component that has reloaded",
            ));
        };
        if let Some(frame) = graph.frames.last_mut() {
            frame.insert(id, node.version);
        }
        if let Some(error) = &node.error {
            return Err(mlua::Error::external(error.clone()));
        }
        match &node.value {
            Some(key) => lua.registry_value(key),
            None => Ok(LuaValue::Nil),
        }
    }

    /// Whether computed `id` may need to run, without running anything.
    fn may_be_stale(&self, graph: &ComputedGraph, id: u64, depth: usize) -> bool {
        let Some(node) = graph.nodes.get(&id) else {
            return false;
        };
        if node.value.is_none() && node.error.is_none()
            || node.dirty
            || node.revision != self.revision.load(Ordering::Acquire)
            || self.services_changed(node)
            || clock_changed(node)
        {
            return true;
        }
        depth < 64
            && node.sources.iter().any(|(source, version)| {
                graph
                    .nodes
                    .get(source)
                    .is_none_or(|dependency| dependency.version != *version)
                    || self.may_be_stale(graph, *source, depth + 1)
            })
    }

    /// Whether `id` may need to run or holds a version an effect did not see.
    pub(super) fn changed_since(&self, id: u64, version: u64) -> bool {
        let graph = self.graph.lock().unwrap();
        graph
            .nodes
            .get(&id)
            .is_none_or(|node| node.version != version)
            || self.may_be_stale(&graph, id, 0)
    }

    fn globals_unpublished(&self) -> bool {
        if !self.has_globals.load(Ordering::Acquire) {
            return false;
        }
        let graph = self.graph.lock().unwrap();
        graph.globals.values().any(|id| {
            graph
                .nodes
                .get(id)
                .is_some_and(|node| node.published != Some(node.version))
                || self.may_be_stale(&graph, *id, 0)
        })
    }

    fn services_changed(&self, node: &ComputedNode) -> bool {
        if node.services.is_empty() {
            return false;
        }
        let services = self.services.lock().unwrap();
        node.services.iter().any(|(name, (previous, fields))| {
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

    /// Bring computed `id` up to date. A failed evaluation is not an error
    /// here: it is stored on the computed and raised to its readers. Only a
    /// cycle through a computed being evaluated is returned.
    pub(super) fn refresh(&self, lua: &Lua, id: u64) -> Result<(), ScriptError> {
        let sources = {
            let graph = self.graph.lock().unwrap();
            if graph.computing.contains(&id) {
                return Err(self.cycle_error(&graph, id));
            }
            let Some(node) = graph.nodes.get(&id) else {
                return Ok(());
            };
            if node.value.is_none() && node.error.is_none()
                || node.dirty
                || node.revision != self.revision.load(Ordering::Acquire)
                || self.services_changed(node)
                || clock_changed(node)
            {
                drop(graph);
                return self.recompute(lua, id);
            }
            node.sources.clone()
        };
        for (source, version) in sources {
            // A source being evaluated is one this computed read last time;
            // evaluating it again decides whether it still does.
            if self.graph.lock().unwrap().computing.contains(&source) {
                return self.recompute(lua, id);
            }
            self.refresh(lua, source)?;
            if self.version(source) != Some(version) {
                return self.recompute(lua, id);
            }
        }
        Ok(())
    }

    fn cycle_error(&self, graph: &ComputedGraph, id: u64) -> ScriptError {
        let label = |id: &u64| {
            graph
                .nodes
                .get(id)
                .map_or_else(String::new, |node| node.label.clone())
        };
        let start = graph
            .computing
            .iter()
            .position(|computing| *computing == id)
            .unwrap_or(0);
        let path: Vec<String> = graph.computing[start + 1..]
            .iter()
            .chain(std::iter::once(&id))
            .map(label)
            .collect();
        ScriptError::LuaError(format!(
            "computed {} reads itself through {}",
            label(&id),
            path.join(" -> ")
        ))
    }

    fn recompute(&self, lua: &Lua, id: u64) -> Result<(), ScriptError> {
        let (callback, label, previous_data) = {
            let mut graph = self.graph.lock().unwrap();
            if graph.computing.contains(&id) {
                return Err(self.cycle_error(&graph, id));
            }
            let Some(node) = graph.nodes.get(&id) else {
                return Ok(());
            };
            let callback = lua
                .registry_value::<Function>(&node.callback)
                .map_err(lua_err)?;
            let label = node.label.clone();
            let previous_data = node.data.clone();
            graph.computing.push(id);
            graph.frames.push(HashMap::new());
            (callback, label, previous_data)
        };
        let revision = self.revision.load(Ordering::Acquire);
        let outer_reads = self.member_reads.lock().unwrap().replace(HashSet::new());
        let outer_tracking = self.tracking_members.swap(true, Ordering::AcqRel);
        let outer_storage = self.tracking_storage.swap(true, Ordering::AcqRel);
        let observing = outer_reads.is_some();
        if !observing {
            self.observe_compound_globals();
        }
        let previous_service_reads = std::mem::take(&mut *self.service_reads.lock().unwrap());
        let previous_clock_reads = self.clock_reads.lock().unwrap().replace((false, false));
        let result = {
            let guard = self.budget.begin_context_callback(&self.realm_budget, lua);
            match callback.call::<LuaValue>(()) {
                Ok(value) => guard
                    .finish()
                    .map(|()| value)
                    .map_err(mlua::Error::external),
                Err(error) => Err(error),
            }
        };
        let (clock_second_read, clock_minute_read) = {
            let mut guard = self.clock_reads.lock().unwrap();
            let current = std::mem::replace(&mut *guard, previous_clock_reads).unwrap_or_default();
            if let Some(outer) = guard.as_mut() {
                outer.0 |= current.0;
                outer.1 |= current.1;
            }
            current
        };
        let service_reads = {
            let mut tracked = self.service_reads.lock().unwrap();
            let reads = std::mem::replace(&mut *tracked, previous_service_reads);
            for (service, fields) in &reads {
                tracked
                    .entry(service.clone())
                    .or_default()
                    .extend(fields.iter().cloned());
            }
            reads
        };
        let reads = self.member_reads.lock().unwrap().take().unwrap_or_default();
        if observing {
            let outer = outer_reads.as_ref().expect("observing has outer reads");
            self.reobserve(reads.iter().filter(|name| !outer.contains(*name)));
        } else {
            self.restore_compound_globals();
        }
        *self.member_reads.lock().unwrap() = outer_reads;
        self.tracking_members.store(outer_tracking, Ordering::Release);
        self.tracking_storage.store(outer_storage, Ordering::Release);

        let value_data = match &result {
            Ok(value) => table_data_from_previous(lua, value, previous_data.as_ref()),
            Err(_) => None,
        };
        let services = {
            let state = self.services.lock().unwrap();
            service_reads
                .into_iter()
                .map(|(name, fields)| {
                    let payload = state.payload(&name);
                    (name, (payload, fields))
                })
                .collect()
        };
        let graph = &mut *self.graph.lock().unwrap();
        graph.computing.pop();
        let sources = graph.frames.pop().unwrap_or_default();
        let members: HashSet<String> = reads
            .into_iter()
            .filter(|name| !graph.globals.contains_key(name))
            .collect();
        let Some(node) = graph.nodes.get_mut(&id) else {
            return Ok(());
        };
        let previous_members = std::mem::replace(&mut node.members, members.clone());
        node.services = services;
        node.sources = sources;
        node.revision = revision;
        let next_second = clock_second_read.then(super::helpers::current_unix_second);
        let next_minute = clock_minute_read.then(super::helpers::current_unix_minute);
        let clock_deadline_changed =
            node.clock_second != next_second || node.clock_minute != next_minute;
        node.clock_second = next_second;
        node.clock_minute = next_minute;
        if clock_deadline_changed {
            super::tasks::schedule_changed();
        }
        match result {
            Ok(value) => {
                node.dirty = false;
                let unchanged = node.error.is_none()
                    && node.value.as_ref().is_some_and(|key| {
                        match (&node.data, &value_data) {
                            (Some(previous), Some(next)) => {
                                Arc::ptr_eq(previous, next) || reactive_values_equal(previous, next)
                            }
                            _ => lua
                                .registry_value::<LuaValue>(key)
                                .is_ok_and(|previous| previous == value),
                        }
                    });
                if !unchanged {
                    node.value = Some(lua.create_registry_value(value).map_err(lua_err)?);
                    node.data = value_data;
                    node.version += 1;
                }
                node.error = None;
            }
            Err(error) => {
                let transient = is_transient_resource_error(&error);
                node.dirty = transient;
                node.error = Some(computed_error(&label, error));
                node.version += 1;
            }
        }
        for name in previous_members.difference(&members) {
            if let Some(readers) = graph.readers.get_mut(name) {
                readers.remove(&id);
            }
        }
        for name in members {
            graph.readers.entry(name).or_default().insert(id);
        }
        Ok(())
    }

    /// Move every user table global out of `_ENV` behind its `__index`, so
    /// the computed's reads of them are recorded as scalar reads are.
    fn observe_compound_globals(&self) {
        let builtins = Arc::clone(&self.builtins.lock().unwrap());
        let names: Vec<(String, Table)> = self
            .env
            .pairs::<String, LuaValue>()
            .filter_map(Result::ok)
            .filter_map(|(name, value)| match value {
                LuaValue::Table(table)
                    if !name.starts_with("__") && !builtins.contains(&name) =>
                {
                    Some((name, table))
                }
                _ => None,
            })
            .collect();
        for (name, table) in names {
            let _ = self.observed.raw_set(name.as_str(), table);
            let _ = self.env.raw_set(name, LuaValue::Nil);
        }
    }

    fn restore_compound_globals(&self) {
        let moved: Vec<(String, LuaValue)> = self
            .observed
            .pairs::<String, LuaValue>()
            .filter_map(Result::ok)
            .collect();
        for (name, value) in moved {
            let _ = self.env.raw_set(name, value);
        }
        let _ = self.observed.clear();
    }

    /// Hide again the table globals this computed read, so the running
    /// effect or computed that read it still records its own first read.
    fn reobserve<'a>(&self, names: impl Iterator<Item = &'a String>) {
        let builtins = Arc::clone(&self.builtins.lock().unwrap());
        for name in names {
            if builtins.contains(name) {
                continue;
            }
            if let Ok(LuaValue::Table(table)) = self.env.raw_get::<LuaValue>(name.as_str()) {
                let _ = self.observed.raw_set(name.as_str(), table);
                let _ = self.env.raw_set(name.as_str(), LuaValue::Nil);
            }
        }
    }
}

fn assignment_error(name: &str) -> mlua::Error {
    mlua::Error::runtime(format!(
        "cannot assign to {name}: it holds a computed value; change what the computed reads instead"
    ))
}

/// Errors raised by a computed the failing one read are already labelled.
fn computed_error(label: &str, error: mlua::Error) -> ScriptError {
    fn raised_by_host(error: &mlua::Error) -> bool {
        match error {
            mlua::Error::CallbackError { cause, .. } => raised_by_host(cause),
            mlua::Error::ExternalError(_) => true,
            _ => false,
        }
    }
    let nested = raised_by_host(&error);
    match map_lua_error(error) {
        ScriptError::LuaError(message) if !nested => {
            ScriptError::LuaError(format!("computed {label}: {message}"))
        }
        error => error,
    }
}

fn clock_changed(node: &ComputedNode) -> bool {
    node.clock_second
        .is_some_and(|prev| prev != super::helpers::current_unix_second())
        || node
            .clock_minute
            .is_some_and(|prev| prev != super::helpers::current_unix_minute())
}

fn is_transient_resource_error(error: &mlua::Error) -> bool {
    match error {
        mlua::Error::MemoryError(_) => true,
        mlua::Error::CallbackError { cause, .. } => is_transient_resource_error(cause),
        mlua::Error::ExternalError(err) => err.is::<crate::policy::ResourceLimit>(),
        _ => false,
    }
}

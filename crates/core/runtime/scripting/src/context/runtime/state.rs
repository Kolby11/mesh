use super::super::ScriptError;
use super::super::element_ref::install_bound_element_proxies;
use super::super::lookup::{lua_err, map_lua_error};
use super::super::proxy::{
    channel_subscribers, dispatch_event_subscribers, existing_interface_event,
};
use super::*;
use mesh_core_elements::VariableStore;
use mlua::{LuaSerdeExt, Value as LuaValue};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, atomic::Ordering};

impl ScriptContext {
    /// Copy a capability-authorized service payload into this context's
    /// Rust-owned snapshot store. Interface proxies read that store lazily.
    pub fn apply_service_payload(&mut self, service: &str, payload: &Value) -> bool {
        let fingerprint = Self::service_payload_fingerprint(payload);
        self.apply_service_payload_with_fingerprint(service, payload, fingerprint)
    }

    /// Hash a service payload once for reuse across a multi-context fan-out.
    pub fn service_payload_fingerprint(payload: &Value) -> u64 {
        json_value_fingerprint(payload)
    }

    /// Apply a payload with the dispatcher's fingerprint, so the same JSON is
    /// not re-hashed in every component context on a surface.
    pub fn apply_service_payload_with_fingerprint(
        &mut self,
        service: &str,
        payload: &Value,
        payload_fingerprint: u64,
    ) -> bool {
        self.apply_service_payload_with_generation(service, payload, payload_fingerprint, None, 0)
    }

    /// Apply a snapshot carrying the provider identity and the shell's
    /// monotonic service-state generation. Stale snapshots are discarded in
    /// the Rust-owned store before they can affect proxy reads or reactivity.
    pub fn apply_service_payload_with_generation(
        &mut self,
        service: &str,
        payload: &Value,
        payload_fingerprint: u64,
        source_module: Option<&str>,
        source_generation: u64,
    ) -> bool {
        if !self.can_read_service_interface(service) {
            return false;
        }
        self.service_context_state.lock().unwrap().update(
            service,
            payload,
            payload_fingerprint,
            source_module,
            source_generation,
        )
    }

    /// [`Self::apply_service_payload_with_generation`] sharing the caller's
    /// snapshot instead of copying it into this context.
    pub fn apply_shared_service_payload_with_generation(
        &mut self,
        service: &str,
        payload: &Arc<Value>,
        payload_fingerprint: u64,
        source_module: Option<&str>,
        source_generation: u64,
    ) -> bool {
        if !self.can_read_service_interface(service) {
            return false;
        }
        self.service_context_state.lock().unwrap().update_shared(
            service,
            payload,
            payload_fingerprint,
            source_module,
            source_generation,
        )
    }

    /// Generation of the last capability-authorized service snapshot in this
    /// context. Equal payloads do not advance it.
    pub fn service_context_generation(&self) -> u64 {
        self.service_context_state.lock().unwrap().generation()
    }

    pub fn service_payload_generation(&self, service: &str) -> Option<u64> {
        self.service_context_state
            .lock()
            .unwrap()
            .payload_generation(service)
    }

    /// Publish per-paint element metrics so live `refs.<name>` reads reflect the
    /// current frame. The `{ name -> fields }` object stays in a
    /// context-owned Rust store; each proxy lowers only its own entry into Lua.
    pub fn apply_element_metrics(&mut self, metrics: &Value) {
        self.apply_element_metrics_inner(Arc::new(metrics.clone()));
    }

    /// Publish element metrics only when the producer's full-snapshot
    /// fingerprint differs from the last snapshot installed in this context.
    pub fn apply_element_metrics_with_fingerprint(&mut self, metrics: &Value, fingerprint: u64) {
        if self.last_element_metrics_fingerprint == Some(fingerprint) {
            return;
        }
        self.apply_element_metrics_inner(Arc::new(metrics.clone()));
        self.last_element_metrics_fingerprint = Some(fingerprint);
    }

    /// Publish an already shared snapshot without cloning its JSON tree.
    pub fn apply_shared_element_metrics_with_fingerprint(
        &mut self,
        metrics: Arc<Value>,
        fingerprint: u64,
    ) {
        if self.last_element_metrics_fingerprint == Some(fingerprint) {
            return;
        }
        self.apply_element_metrics_inner(metrics);
        self.last_element_metrics_fingerprint = Some(fingerprint);
    }

    fn apply_element_metrics_inner(&mut self, metrics: Arc<Value>) {
        let _ = self.ensure_initialized();
        self.shared_element_metrics
            .lock()
            .unwrap()
            .replace(Arc::clone(&metrics));
        let _ = install_bound_element_proxies(
            self.lua(),
            self.env(),
            metrics.as_ref(),
            Arc::clone(&self.shared_element_metrics),
            Arc::clone(&self.shared_element_actions),
            Arc::clone(&self.pending_side_channels),
            self.budget.clone(),
        );
    }

    pub fn emit_interface_event(
        &mut self,
        service: &str,
        event_name: &str,
        payload: &Value,
    ) -> Result<(), ScriptError> {
        self.ensure_initialized()?;
        // Only the capability-checked proxy can create a subscription channel.
        let Some(channel) = existing_interface_event(self.env(), service, event_name)
            .map_err(lua_err)? else {
            return Ok(());
        };
        let guard = self.begin_callback();
        let subscribers = channel_subscribers(&channel).map_err(lua_err)?;
        let lua_payload = self.lua().to_value(payload).map_err(lua_err)?;
        dispatch_event_subscribers(
            &subscribers,
            lua_payload,
            &format!("{service}.{event_name}"),
        )
        .map_err(map_lua_error)?;
        guard.finish().map_err(ScriptError::ResourceLimit)?;
        self.sync_state_from_lua();
        self.sync_side_channels();
        Ok(())
    }

    /// Seed a host-owned global in this component's `_ENV`.
    ///
    /// Frontend contexts share one thread-local realm, so module- or
    /// instance-specific values must never reach `lua.globals()`. Registering
    /// the key as a builtin also keeps it out of reactive-global discovery: the
    /// host owns it, scripts read it through their normal environment.
    pub fn seed_context_global(&mut self, name: &str, value: Value) -> Result<(), ScriptError> {
        self.ensure_initialized()?;
        let lua_value = self.lua().to_value(&value).map_err(lua_err)?;
        self.env().raw_set(name, lua_value).map_err(map_lua_error)?;
        self.builtin_globals.insert(name.to_string());
        self.state.set(name.to_string(), value);
        Ok(())
    }

    /// Seed a host-owned table the script may read but never write: an
    /// assignment into it raises a Luau error instead of diverging from the
    /// value the host renders with.
    pub fn seed_readonly_context_global(
        &mut self,
        name: &str,
        value: Value,
    ) -> Result<(), ScriptError> {
        self.seed_context_global(name, value)?;
        if let mlua::Value::Table(table) = self.env().raw_get(name).map_err(map_lua_error)? {
            table.set_readonly(true);
        }
        Ok(())
    }

    /// Seed a read-only host global as [`Self::seed_readonly_context_global`]
    /// does, and return whether the script, a template expression or a library
    /// has read an earlier value. Until one has, nothing can depend on the
    /// global, so replacing it leaves the state clean.
    pub fn seed_observed_context_global(
        &mut self,
        name: &str,
        value: Value,
    ) -> Result<bool, ScriptError> {
        self.ensure_initialized()?;
        let read = !self
            .env()
            .raw_get::<LuaValue>(name)
            .map_err(map_lua_error)?
            .is_nil();
        if read {
            self.seed_readonly_context_global(name, value)?;
            return Ok(true);
        }
        let lua_value = self.lua().to_value(&value).map_err(lua_err)?;
        if let mlua::Value::Table(table) = &lua_value {
            table.set_readonly(true);
        }
        self.unread_host_globals
            .as_ref()
            .expect("initialized above")
            .raw_set(name, lua_value)
            .map_err(map_lua_error)?;
        self.builtin_globals.insert(name.to_string());
        self.state
            .variables
            .insert(name.to_string(), Arc::new(value));
        Ok(false)
    }

    /// Set a public member on *this component's* `_ENV`, alongside the script's
    /// own bare assignments. Unlike [`Self::seed_context_global`], it
    /// participates in reactive synchronization — for pushing a value into a
    /// member the component declared, such as syncing a portal `hidden={...}`
    /// binding after the shell showed the surface itself.
    ///
    /// The Luau environment is updated before the Rust snapshot. If the Luau
    /// write fails, the Rust snapshot is left untouched, so callers can return
    /// the error without exposing a value to only one side of the runtime.
    pub fn set_member_state(&mut self, name: &str, value: Value) -> Result<(), ScriptError> {
        self.ensure_initialized()?;
        let lua_value = self.lua().to_value(&value).map_err(lua_err)?;
        self.env().set(name, lua_value).map_err(map_lua_error)?;
        let generation = self.state.mutation_generation();
        self.state.set(name.to_string(), value);
        if self.state.mutation_generation() != generation {
            self.record_member_change(name, None);
        }
        if name == "props" {
            self.attach_prop_introspection()?;
        }
        Ok(())
    }

    /// Publish several host-owned members as one state update.
    ///
    /// Conversion happens before the first Lua write. If a Lua metamethod
    /// rejects a later write, both the raw environment tables and the Rust
    /// snapshot are restored, so callers never expose a partially published
    /// prop set to the renderer or to Luau.
    /// Changed members invalidate template readers and cached expressions.
    pub fn set_member_states(
        &mut self,
        members: &HashMap<String, Value>,
        skip_unchanged: bool,
    ) -> Result<(), ScriptError> {
        self.ensure_initialized()?;

        let mut updates = members
            .iter()
            .filter(|(name, value)| {
                !skip_unchanged
                    || self
                        .state
                        .get_ref(name.as_str())
                        .is_none_or(|current| {
                            !crate::context::state::reactive_values_equal(current, value)
                        })
            })
            .map(|(name, value)| {
                self.lua()
                    .to_value(value)
                    .map(|lua_value| (name.clone(), value.clone(), lua_value))
                    .map_err(lua_err)
            })
            .collect::<Result<Vec<_>, _>>()?;
        updates.sort_by(|left, right| left.0.cmp(&right.0));
        if updates.is_empty() {
            return Ok(());
        }

        let env = self.env().clone();
        let reactive = self
            .reactive_scalar_globals
            .as_ref()
            .expect("reactive scalar table initialized with _ENV")
            .clone();
        let previous = updates
            .iter()
            .map(|(name, _, _)| {
                Ok::<_, ScriptError>((
                    name.clone(),
                    reactive
                        .raw_get::<LuaValue>(name.as_str())
                        .map_err(lua_err)?,
                    env.raw_get::<LuaValue>(name.as_str()).map_err(lua_err)?,
                ))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let previous_state = self.state.clone();
        let previous_assigned = self.assigned_global_keys.lock().unwrap().clone();
        let previous_pending = self.pending_assigned_global_keys.load(Ordering::Acquire);

        for (name, _, lua_value) in &updates {
            if let Err(error) = env
                .set(name.as_str(), lua_value.clone())
                .map_err(map_lua_error)
            {
                for (name, reactive_value, env_value) in &previous {
                    let _ = reactive.raw_set(name.as_str(), reactive_value.clone());
                    let _ = env.raw_set(name.as_str(), env_value.clone());
                }
                self.state = previous_state;
                *self.assigned_global_keys.lock().unwrap() = previous_assigned;
                self.pending_assigned_global_keys
                    .store(previous_pending, Ordering::Release);
                return Err(error);
            }
        }

        let republished_props = updates.iter().any(|(name, _, _)| name == "props");
        for (name, value, _) in updates {
            let generation = self.state.mutation_generation();
            self.state.set(name.clone(), value);
            if self.state.mutation_generation() != generation {
                self.record_member_change(&name, None);
            }
        }
        if republished_props {
            self.attach_prop_introspection()?;
        }
        Ok(())
    }

    /// Set a public member only when its Rust-side value changed. Host code
    /// re-publishes props on every tree rebuild; skipping unchanged writes
    /// avoids JSON-to-Lua conversion, an `_ENV` mutation, and a public-member
    /// object rebuild.
    pub fn set_member_state_if_changed(
        &mut self,
        name: &str,
        value: Value,
    ) -> Result<bool, ScriptError> {
        if self
            .state
            .get_ref(name)
            .is_some_and(|current| current == &value)
        {
            return Ok(false);
        }
        self.set_member_state(name, value)?;
        Ok(true)
    }

    /// Borrow a candidate value and clone only when the member changed. The
    /// preferred form for host-owned snapshots such as props: an unchanged
    /// rebuild compares without cloning a nested JSON value just to discard it.
    pub fn set_member_state_if_changed_ref(
        &mut self,
        name: &str,
        value: &Value,
    ) -> Result<bool, ScriptError> {
        if self
            .state
            .get_ref(name)
            .is_some_and(|current| current == value)
        {
            return Ok(false);
        }
        self.set_member_state(name, value.clone())?;
        Ok(true)
    }

    /// Return the just-finished scope's reads while retaining the union for
    /// service dispatch. A loop binding often reads no services at all.
    pub(super) fn finish_service_reads(
        &self,
        previous: HashMap<String, HashSet<String>>,
    ) -> HashMap<String, HashSet<String>> {
        let mut tracked = self.tracked_service_fields.lock().unwrap();
        let reads = std::mem::replace(&mut *tracked, previous);
        for (service, fields) in &reads {
            if let Some(known) = tracked.get_mut(service) {
                for field in fields {
                    if !known.contains(field) {
                        known.insert(field.clone());
                    }
                }
            } else {
                tracked.insert(service.clone(), fields.clone());
            }
        }
        reads
    }

    pub fn tracked_service_fields(&self) -> HashMap<String, HashSet<String>> {
        self.tracked_service_fields.lock().unwrap().clone()
    }

    /// Order-independent fingerprint of what [`Self::tracked_service_fields`]
    /// and [`Self::subscribed_interface_events`] report: each service with a
    /// tracked field and each subscribed event, summed without allocating.
    /// Equal fingerprints across frames mean an unchanged observation set.
    pub fn service_observation_fingerprint(&self) -> u64 {
        let mut fingerprint = 0u64;
        for (service, fields) in self.tracked_service_fields.lock().unwrap().iter() {
            if !fields.is_empty() {
                fingerprint = fingerprint.wrapping_add(observation_item_hash(0, service, ""));
            }
        }
        for (service, events) in self.subscribed_interface_events.lock().unwrap().iter() {
            for (event, count) in events {
                if *count > 0 {
                    fingerprint =
                        fingerprint.wrapping_add(observation_item_hash(1, service, event));
                }
            }
        }
        fingerprint
    }

    pub fn has_tracked_fields_for_service(&self, service: &str) -> bool {
        self.tracked_service_fields
            .lock()
            .unwrap()
            .get(service)
            .is_some_and(|fields| !fields.is_empty())
    }

    pub fn tracked_fields_for_service(&self, service: &str) -> HashSet<String> {
        self.tracked_service_fields
            .lock()
            .unwrap()
            .get(service)
            .cloned()
            .unwrap_or_default()
    }

    pub fn tracked_service_fields_changed(
        &self,
        service: &str,
        previous: Option<&Value>,
        next: &Value,
    ) -> bool {
        let tracked_service_fields = self.tracked_service_fields.lock().unwrap();
        let Some(tracked_fields) = tracked_service_fields.get(service) else {
            return false;
        };
        tracked_fields.iter().any(|field| {
            let previous_value = previous.and_then(|value| value.get(field));
            let next_value = next.get(field);
            previous_value != next_value
        })
    }

    pub fn clear_tracked_service_fields(&self) {
        let mut tracked = self.tracked_service_fields.lock().unwrap();
        if !tracked.is_empty() {
            tracked.clear();
            crate::context::observations_changed();
        }
    }

    pub fn subscribed_interface_events(&self) -> HashMap<String, HashSet<String>> {
        self.subscribed_interface_events
            .lock()
            .unwrap()
            .iter()
            .map(|(service, events)| {
                (
                    service.clone(),
                    events
                        .iter()
                        .filter(|(_, count)| **count > 0)
                        .map(|(event, _)| event.clone())
                        .collect(),
                )
            })
            .filter(|(_, events): &(String, HashSet<String>)| !events.is_empty())
            .collect()
    }

    pub fn has_interface_event_subscription_for_service(&self, service: &str) -> bool {
        self.subscribed_interface_events
            .lock()
            .unwrap()
            .get(service)
            .is_some_and(|events| events.values().any(|count| *count > 0))
    }

    pub fn is_subscribed_to_interface_event(&self, service: &str, event_name: &str) -> bool {
        self.subscribed_interface_events
            .lock()
            .unwrap()
            .get(service)
            .and_then(|events| events.get(event_name))
            .is_some_and(|count| *count > 0)
    }

    pub fn clear_subscribed_interface_events(&self) {
        let mut tracked = self.subscribed_interface_events.lock().unwrap();
        if !tracked.is_empty() {
            tracked.clear();
            crate::context::observations_changed();
        }
    }

    pub fn tracked_storage_keys(&self) -> HashSet<String> {
        self.tracked_storage_keys.lock().unwrap().clone()
    }

    pub fn clear_tracked_storage_keys(&self) {
        self.tracked_storage_keys.lock().unwrap().clear();
    }

    pub fn public_field_names(&self) -> Vec<String> {
        let mut names = self.state.keys();
        names.sort();
        names
    }

    pub fn public_function_names(&mut self) -> Vec<String> {
        let _ = self.ensure_initialized();
        let mut names = self
            .env()
            .pairs::<String, LuaValue>()
            .filter_map(|pair| {
                let (name, value) = pair.ok()?;
                if self.builtin_globals.contains(&name)
                    || name.starts_with("__mesh_")
                    || is_reserved_runtime_hook(&name)
                    || !matches!(value, LuaValue::Function(_))
                {
                    return None;
                }
                Some(name)
            })
            .collect::<Vec<_>>();
        names.sort();
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_capability::CapabilitySet;

    #[test]
    fn failed_member_state_write_preserves_luau_and_rust_snapshots() {
        let mut context = ScriptContext::new("@mesh/transactional-props", CapabilitySet::default())
            .expect("script context");
        context
            .ensure_initialized()
            .expect("initialize script context");

        let old_value = serde_json::json!("old");
        let old_lua_value = context
            .lua()
            .to_value(&old_value)
            .expect("convert old value");
        context
            .reactive_scalar_globals
            .as_ref()
            .expect("reactive globals")
            .raw_set("label", old_lua_value)
            .expect("seed reactive value");
        context.state.set("label", old_value.clone());

        let metatable = context.lua().create_table().expect("environment metatable");
        let reactive_scalar_reads = context
            .reactive_scalar_globals
            .as_ref()
            .expect("reactive globals")
            .clone();
        metatable
            .set(
                "__index",
                context
                    .lua()
                    .create_function(move |_, (_, key): (mlua::Table, String)| {
                        reactive_scalar_reads.raw_get::<LuaValue>(key)
                    })
                    .expect("reactive read function"),
            )
            .expect("install reactive read");
        context
            .env()
            .set_metatable(Some(metatable.clone()))
            .expect("set environment metatable");
        let blocked_write = context
            .lua()
            .create_function(
                |_, _: (mlua::Table, String, LuaValue)| -> mlua::Result<()> {
                    Err(mlua::Error::RuntimeError(
                        "blocked member write".to_string(),
                    ))
                },
            )
            .expect("blocked write function");
        metatable
            .set("__newindex", blocked_write)
            .expect("install blocked write");

        assert!(
            context
                .set_member_state("label", serde_json::json!("new"))
                .is_err()
        );
        assert_eq!(context.state.get("label"), Some(old_value.clone()));

        let luau_value = context
            .env()
            .get::<LuaValue>("label")
            .expect("read Luau member");
        assert_eq!(
            context
                .lua()
                .from_value::<Value>(luau_value)
                .expect("decode Luau member"),
            old_value
        );

        let old_title = serde_json::json!("old title");
        let old_title_lua_value = context
            .lua()
            .to_value(&old_title)
            .expect("convert old title value");
        context
            .reactive_scalar_globals
            .as_ref()
            .expect("reactive globals")
            .raw_set("title", old_title_lua_value)
            .expect("seed reactive title");
        context.state.set("title", old_title.clone());

        let updates = HashMap::from([
            ("label".to_string(), serde_json::json!("new")),
            ("title".to_string(), serde_json::json!("new title")),
        ]);
        assert!(context.set_member_states(&updates, false).is_err());
        assert_eq!(context.state.get("label"), Some(old_value.clone()));
        assert_eq!(context.state.get("title"), Some(old_title.clone()));
    }
}

/// One item of a service observation fingerprint. Items are summed, so the
/// hash must not be a plain XOR of its parts, or repeated items would cancel.
pub fn observation_item_hash(kind: u8, service: &str, member: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    kind.hash(&mut hasher);
    service.hash(&mut hasher);
    member.hash(&mut hasher);
    hasher.finish()
}

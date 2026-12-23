use mesh_core_elements::{VariableStore, VirtualRange};
use mesh_core_locale::{LocalizedTextResolution, ModuleTranslator};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex};

/// Rust-owned service snapshots visible to one script context.
///
/// The store is deliberately independent of the Lua realm. Contexts may share
/// a thread VM, but each context gets its own store and each changed payload is
/// stamped with the store generation that published it. Lua receives copied
/// fields through the service proxy rather than a mutable backing table.
#[derive(Debug, Default)]
pub struct ServiceContextState {
    generation: u64,
    payloads: HashMap<String, ServicePayload>,
    read_origins: ServiceReadOrigins,
}

/// Which services a context's proxies were read from, split by whether a
/// template expression was being evaluated. A template read only matters
/// while its surface shows; any other read (effect, task, handler, top-level
/// script) can act on a hidden surface.
#[derive(Debug, Default)]
struct ServiceReadOrigins {
    template_depth: u32,
    foreground: HashSet<String>,
    background: HashSet<String>,
    /// Sum of [`crate::observation_item_hash`] over both sets.
    fingerprint: u64,
}

#[derive(Debug)]
struct ServicePayload {
    generation: u64,
    source_module: Option<String>,
    source_generation: u64,
    fingerprint: u64,
    value: Arc<Value>,
}

impl ServiceContextState {
    /// Publish a snapshot, rejecting an older source generation before it can
    /// replace the value visible to the script. A zero source generation is
    /// reserved for local/synthetic callers that do not have a provider
    /// epoch; once a versioned snapshot is present, those callers cannot
    /// overwrite it.
    pub fn update(
        &mut self,
        service: &str,
        payload: &Value,
        fingerprint: u64,
        source_module: Option<&str>,
        source_generation: u64,
    ) -> bool {
        self.update_with(
            service,
            payload,
            || Arc::new(payload.clone()),
            fingerprint,
            source_module,
            source_generation,
        )
    }

    /// [`Self::update`] for a snapshot the caller already holds behind an
    /// `Arc`; every context on a surface then shares one copy of it.
    pub fn update_shared(
        &mut self,
        service: &str,
        payload: &Arc<Value>,
        fingerprint: u64,
        source_module: Option<&str>,
        source_generation: u64,
    ) -> bool {
        self.update_with(
            service,
            payload,
            || Arc::clone(payload),
            fingerprint,
            source_module,
            source_generation,
        )
    }

    fn update_with(
        &mut self,
        service: &str,
        payload: &Value,
        stored: impl FnOnce() -> Arc<Value>,
        fingerprint: u64,
        source_module: Option<&str>,
        source_generation: u64,
    ) -> bool {
        if let Some(current) = self.payloads.get(service) {
            if source_generation == 0 && current.source_generation != 0 {
                return false;
            }
            if source_generation != 0 && current.source_generation != 0 {
                if source_generation < current.source_generation {
                    return false;
                }
                if source_generation == current.source_generation
                    && current.source_module.as_deref() != source_module
                {
                    return false;
                }
            }
        }

        if let Some(current) = self.payloads.get_mut(service)
            && current.fingerprint == fingerprint
            && current.value.as_ref() == payload
        {
            current.source_module = source_module.map(str::to_owned);
            current.source_generation = source_generation;
            return false;
        }

        self.generation = self.generation.wrapping_add(1);
        self.payloads.insert(
            service.to_string(),
            ServicePayload {
                generation: self.generation,
                source_module: source_module.map(str::to_owned),
                source_generation,
                fingerprint,
                value: stored(),
            },
        );
        true
    }

    pub fn clear(&mut self) {
        self.read_origins = ServiceReadOrigins::default();
        if self.payloads.is_empty() {
            return;
        }
        self.payloads.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn payload_generation(&self, service: &str) -> Option<u64> {
        self.payloads.get(service).map(|payload| payload.generation)
    }

    #[cfg(test)]
    pub fn fingerprint(&self, service: &str) -> Option<u64> {
        self.payloads
            .get(service)
            .map(|payload| payload.fingerprint)
    }

    /// Shared handle to a service's current payload. Readers convert fields
    /// from it after releasing the state lock, without cloning JSON.
    pub fn payload(&self, service: &str) -> Option<Arc<Value>> {
        self.payloads
            .get(service)
            .map(|payload| Arc::clone(&payload.value))
    }

    /// Attribute a proxy read of `service` to template evaluation when one is
    /// in progress, and to background work otherwise.
    pub(crate) fn record_read(&mut self, service: &str) {
        let origins = &mut self.read_origins;
        let (set, kind) = if origins.template_depth > 0 {
            (&mut origins.foreground, 3)
        } else {
            (&mut origins.background, 4)
        };
        if !set.contains(service) {
            set.insert(service.to_string());
            super::observations_changed();
            origins.fingerprint = origins
                .fingerprint
                .wrapping_add(crate::observation_item_hash(kind, service, ""));
        }
    }

    pub(crate) fn enter_template(&mut self) {
        self.read_origins.template_depth += 1;
    }

    pub(crate) fn exit_template(&mut self) {
        self.read_origins.template_depth = self.read_origins.template_depth.saturating_sub(1);
    }

    pub(crate) fn foreground_reads(&self) -> &HashSet<String> {
        &self.read_origins.foreground
    }

    pub(crate) fn background_reads(&self) -> &HashSet<String> {
        &self.read_origins.background
    }

    /// Changes whenever a service enters either read set.
    pub(crate) fn read_origin_fingerprint(&self) -> u64 {
        self.read_origins.fingerprint
    }
}

/// Reactive state exposed to and mutated by Luau scripts. A script write marks
/// the state dirty, which is how the UI layer knows to rebuild the widget tree.
pub struct ScriptState {
    pub(super) variables: HashMap<String, Arc<Value>>,
    pub(super) dirty: bool,
    // Forward get/set to external sources, so the host can expose imported
    // component variables as if they lived in this namespace.
    proxies: HashMap<String, Proxy>,
    host_value_fingerprints: HashMap<String, u64>,
    /// Advances whenever a variable actually changes, so callers can skip
    /// re-serialization when state is provably unchanged since the last flush.
    snapshot_generation: u64,
    cached_snapshot: Mutex<Option<(u64, Value)>>,
    /// Advances on every observable mutation, including the host-value writes
    /// and proxy registrations that deliberately leave `snapshot_generation`
    /// alone, so callers can cache full-state clones safely.
    mutation_generation: u64,
    /// Largest extent of the surface being painted, in px. Only sizes a windowed
    /// list's first build, so it is not state and never invalidates a template.
    virtual_viewport_hint: Option<f32>,
}

impl ScriptState {
    pub fn new() -> Self {
        Self {
            virtual_viewport_hint: None,
            variables: HashMap::new(),
            dirty: false,
            proxies: HashMap::new(),
            host_value_fingerprints: HashMap::new(),
            snapshot_generation: 0,
            cached_snapshot: Mutex::new(None),
            mutation_generation: 0,
        }
    }

    /// Returns a value that advances whenever any variable changes. Callers
    /// can cache this and skip work when it matches the last seen value.
    pub fn snapshot_generation(&self) -> u64 {
        self.snapshot_generation
    }

    /// Proxy getters can change without going through `set()`, so callers that
    /// skip work on `snapshot_generation` must always refresh when this is true.
    pub fn has_proxies(&self) -> bool {
        !self.proxies.is_empty()
    }

    /// Advances on every mutation of any kind. A cached clone stays valid while
    /// this is unchanged: `Clone` does not carry proxies, so live proxy reads
    /// cannot invalidate it.
    pub fn mutation_generation(&self) -> u64 {
        self.mutation_generation
    }

    /// Set a variable and mark state as dirty.
    pub fn set(&mut self, name: impl Into<String>, value: Value) {
        let name = name.into();
        // Forward to the proxy's setter when there is one; a read-only proxy
        // falls back to storing locally.
        if let Some(proxy) = self.proxies.get(&name) {
            if let Some(setter) = &proxy.setter {
                (setter)(value);
                return;
            }
        }

        if self
            .variables
            .get(&name)
            .is_some_and(|previous| reactive_values_equal(previous.as_ref(), &value))
        {
            return;
        }
        self.insert_changed(name, value);
    }

    /// Store a value the caller has already found to differ from the current
    /// one, marking state as dirty. Proxied names keep using [`Self::set`].
    pub fn set_changed(&mut self, name: impl Into<String>, value: Value) {
        let name = name.into();
        if self.proxies.contains_key(&name) {
            self.set(name, value);
            return;
        }
        self.insert_changed(name, value);
    }

    /// [`Self::set`] for a value its owner keeps, stored without a copy.
    pub(super) fn set_shared(&mut self, name: String, value: Arc<Value>) {
        if self.proxies.contains_key(&name) {
            self.set(name, Arc::unwrap_or_clone(value));
        } else if self.variables.get(&name).is_none_or(|previous| {
            !Arc::ptr_eq(previous, &value) && !reactive_values_equal(previous, &value)
        }) {
            self.insert_shared(name, value);
        }
    }

    fn insert_changed(&mut self, name: String, value: Value) {
        self.insert_shared(name, Arc::new(value));
    }

    fn insert_shared(&mut self, name: String, value: Arc<Value>) {
        self.host_value_fingerprints.remove(&name);
        self.variables.insert(name, value);
        self.invalidate_snapshot();
    }

    pub(super) fn replace_records(
        &mut self,
        name: &str,
        mut rows: Vec<Value>,
        moves: Vec<(usize, usize)>,
    ) {
        let value = self.variables.get_mut(name).expect("validated list");
        let previous = Arc::make_mut(value).as_array_mut().expect("validated array");
        for (old, new) in moves {
            rows[new] = previous[old].take();
        }
        *previous = rows;
        self.host_value_fingerprints.remove(name);
        self.invalidate_snapshot();
    }

    pub(super) fn patch_records(&mut self, name: &str, patches: Vec<(usize, Value)>) {
        if patches.is_empty() {
            return;
        }
        let value = self.variables.get_mut(name).expect("validated list");
        let rows = Arc::make_mut(value)
            .as_array_mut()
            .expect("validated array");
        for (index, row) in patches {
            rows[index] = row;
        }
        self.host_value_fingerprints.remove(name);
        self.invalidate_snapshot();
    }

    fn invalidate_snapshot(&mut self) {
        self.dirty = true;
        self.snapshot_generation = self.snapshot_generation.wrapping_add(1);
        self.mutation_generation = self.mutation_generation.wrapping_add(1);
        self.cached_snapshot
            .get_mut()
            .expect("snapshot cache poisoned")
            .take();
    }

    /// Remove a script-owned variable and mark the public state as changed.
    ///
    /// Lua `nil` is the absence of a value, not a JSON null. Keeping the
    /// deletion on the same mutation path as `set` ensures snapshots,
    /// generation keys, and render invalidation all observe the removal.
    pub fn remove(&mut self, name: &str) -> bool {
        let removed_variable = self.variables.remove(name).is_some();
        let removed_fingerprint = self.host_value_fingerprints.remove(name).is_some();
        let removed = removed_variable || removed_fingerprint;
        if !removed {
            return false;
        }
        self.dirty = true;
        self.snapshot_generation = self.snapshot_generation.wrapping_add(1);
        self.mutation_generation = self.mutation_generation.wrapping_add(1);
        self.cached_snapshot
            .get_mut()
            .expect("snapshot cache poisoned")
            .take();
        true
    }

    /// Set a host-produced reactive value using its precomputed fingerprint.
    pub fn set_with_fingerprint(&mut self, name: &str, value: &Value, fingerprint: u64) {
        self.set_fingerprinted_value(name, fingerprint, true, || Arc::new(value.clone()));
    }

    /// Install a host value without advancing the runtime's reactive generation.
    pub fn set_unobserved_value_with_fingerprint(
        &mut self,
        name: &str,
        value: &Value,
        fingerprint: u64,
    ) {
        self.set_fingerprinted_value(name, fingerprint, false, || Arc::new(value.clone()));
    }

    /// Install an immutable host snapshot shared by multiple runtimes.
    pub fn set_shared_value_with_fingerprint(
        &mut self,
        name: &str,
        value: &Arc<Value>,
        fingerprint: u64,
        observed: bool,
    ) {
        self.set_fingerprinted_value(name, fingerprint, observed, || Arc::clone(value));
    }

    /// Construct a reactive host value only if its fingerprint has changed.
    /// Returns whether the value was installed or forwarded to a proxy setter.
    pub fn set_with_fingerprint_lazy(
        &mut self,
        name: &str,
        fingerprint: u64,
        value: impl FnOnce() -> Value,
    ) -> bool {
        self.set_fingerprinted_value(name, fingerprint, true, || Arc::new(value()))
    }

    fn set_fingerprinted_value(
        &mut self,
        name: &str,
        fingerprint: u64,
        observed: bool,
        value: impl FnOnce() -> Arc<Value>,
    ) -> bool {
        if let Some(proxy) = self.proxies.get(name)
            && let Some(setter) = &proxy.setter
        {
            (setter)(Arc::unwrap_or_clone(value()));
            return true;
        }
        if self.host_value_fingerprints.get(name) == Some(&fingerprint) {
            return false;
        }

        self.variables.insert(name.to_owned(), value());
        self.host_value_fingerprints.insert(name.to_owned(), fingerprint);
        if observed {
            self.dirty = true;
            self.snapshot_generation = self.snapshot_generation.wrapping_add(1);
            self.mutation_generation = self.mutation_generation.wrapping_add(1);
        }
        self.cached_snapshot
            .get_mut()
            .expect("snapshot cache poisoned")
            .take();
        true
    }

    /// Set a host-maintained variable without requesting a rebuild — for
    /// render-derived values like layout metrics, which scripts can see but
    /// which must not themselves cause a repaint.
    pub fn set_host_value(&mut self, name: impl Into<String>, value: Value) {
        let name = name.into();
        if self
            .variables
            .get(&name)
            .is_some_and(|previous| reactive_values_equal(previous.as_ref(), &value))
        {
            return;
        }
        self.host_value_fingerprints.remove(&name);
        self.variables.insert(name, Arc::new(value));
        self.mutation_generation = self.mutation_generation.wrapping_add(1);
        self.cached_snapshot
            .get_mut()
            .expect("snapshot cache poisoned")
            .take();
    }

    /// Set a large host-maintained variable using a producer-computed
    /// fingerprint to skip the previous-value deep JSON comparison when the
    /// producer knows the snapshot is unchanged.
    pub fn set_host_value_with_fingerprint(
        &mut self,
        name: impl Into<String>,
        value: Value,
        fingerprint: u64,
    ) {
        self.set_host_shared_value_with_fingerprint(name, Arc::new(value), fingerprint);
    }

    /// Set a shared host-maintained value without cloning its JSON tree.
    pub fn set_host_shared_value_with_fingerprint(
        &mut self,
        name: impl Into<String>,
        value: Arc<Value>,
        fingerprint: u64,
    ) {
        let name = name.into();
        if self
            .host_value_fingerprints
            .get(&name)
            .is_some_and(|previous| *previous == fingerprint)
        {
            return;
        }
        self.variables.insert(name.clone(), value);
        self.host_value_fingerprints.insert(name, fingerprint);
        self.mutation_generation = self.mutation_generation.wrapping_add(1);
        self.cached_snapshot
            .get_mut()
            .expect("snapshot cache poisoned")
            .take();
    }

    /// Check if any variable changed since last tree build.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Reset the dirty flag after tree rebuild.
    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    pub(in crate::context) fn invalidate_function_binding(&mut self) {
        self.dirty = true;
        self.mutation_generation = self.mutation_generation.wrapping_add(1);
    }

    /// Register or replace a proxy for a variable name.
    pub fn register_proxy(
        &mut self,
        name: impl Into<String>,
        getter: Box<dyn Fn() -> Value + Send + Sync + 'static>,
        setter: Option<Box<dyn Fn(Value) + Send + Sync + 'static>>,
    ) {
        let name = name.into();
        self.proxies.insert(name, Proxy { getter, setter });
        self.snapshot_generation = self.snapshot_generation.wrapping_add(1);
        self.mutation_generation = self.mutation_generation.wrapping_add(1);
        self.cached_snapshot
            .get_mut()
            .expect("snapshot cache poisoned")
            .take();
    }

    /// Remove a previously-registered proxy.
    pub fn unregister_proxy(&mut self, name: &str) {
        if self.proxies.remove(name).is_some() {
            self.snapshot_generation = self.snapshot_generation.wrapping_add(1);
            self.mutation_generation = self.mutation_generation.wrapping_add(1);
            self.cached_snapshot
                .get_mut()
                .expect("snapshot cache poisoned")
                .take();
        }
    }

    /// Check if a proxy exists for the given name.
    pub fn has_proxy(&self, name: &str) -> bool {
        self.proxies.contains_key(name)
    }

    #[cfg(test)]
    pub(super) fn value_arc_ptr(&self, name: &str) -> Option<*const Value> {
        self.variables.get(name).map(|value| Arc::as_ptr(value))
    }

    /// Return a JSON object snapshot of all visible state variables.
    pub fn snapshot(&self) -> Value {
        let snapshot = self.variable_snapshot();
        if self.proxies.is_empty() {
            return snapshot;
        }

        let mut object = match snapshot {
            Value::Object(object) => object,
            other => return other,
        };
        for (key, proxy) in &self.proxies {
            object.insert(key.clone(), (proxy.getter)());
        }
        Value::Object(object)
    }

    fn variable_snapshot(&self) -> Value {
        let generation = self.snapshot_generation;
        let mut cached = self
            .cached_snapshot
            .lock()
            .expect("snapshot cache poisoned");
        if let Some((cached_generation, cached_snapshot)) = cached.as_ref()
            && *cached_generation == generation
        {
            return cached_snapshot.clone();
        }

        let snapshot = Value::Object(
            self.variables
                .iter()
                .map(|(key, value)| (key.clone(), value.as_ref().clone()))
                .collect(),
        );
        *cached = Some((generation, snapshot.clone()));
        snapshot
    }
}

/// JSON equality where numbers compare by value. Luau has only doubles, so a
/// host's integer `14` reads back from a script as `14.0`; `serde_json` would
/// call those different and report an unchanged member as written.
pub(in crate::context) fn reactive_values_equal(previous: &Value, next: &Value) -> bool {
    match (previous, next) {
        (Value::Number(previous), Value::Number(next)) => {
            previous == next || previous.as_f64() == next.as_f64()
        }
        (Value::Array(previous), Value::Array(next)) => {
            previous.len() == next.len()
                && previous
                    .iter()
                    .zip(next)
                    .all(|(previous, next)| reactive_values_equal(previous, next))
        }
        (Value::Object(previous), Value::Object(next)) => {
            previous.len() == next.len()
                && previous.iter().all(|(key, previous)| {
                    next.get(key)
                        .is_some_and(|next| reactive_values_equal(previous, next))
                })
        }
        _ => previous == next,
    }
}

impl Default for ScriptState {
    fn default() -> Self {
        Self::new()
    }
}

/// Host-maintained state variable holding each windowed `{#for}` list's built
/// item range, keyed by list identity.
const VIRTUAL_WINDOWS_VARIABLE: &str = "__virtual_windows";

impl ScriptState {
    /// Records the surface extent the first build of a windowed list should
    /// cover. This is not tracked state: it neither marks the state dirty nor
    /// advances any generation.
    pub fn set_virtual_viewport_hint(&mut self, extent: f32) {
        self.virtual_viewport_hint = Some(extent);
    }

    /// Records the range a windowed list should build. Returns whether it
    /// differs from the range already recorded; a change advances the mutation
    /// generation but does not mark the state dirty.
    pub fn set_virtual_window(&mut self, list_id: &str, range: VirtualRange) -> bool {
        if VariableStore::virtual_window(self, list_id) == Some(range) {
            return false;
        }
        let mut windows = match self.variables.get(VIRTUAL_WINDOWS_VARIABLE).map(Arc::as_ref) {
            Some(Value::Object(windows)) => windows.clone(),
            _ => serde_json::Map::new(),
        };
        let (lead, trail) = range
            .spacers
            .map_or((Value::Null, Value::Null), |(lead, trail)| (lead.into(), trail.into()));
        windows.insert(
            list_id.to_owned(),
            serde_json::json!([
                range.first as u64,
                range.last as u64,
                range.extent,
                lead,
                trail,
                range.columns as u64
            ]),
        );
        let value = Value::Object(windows);
        let fingerprint = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            value.to_string().hash(&mut hasher);
            hasher.finish()
        };
        self.set_host_value_with_fingerprint(VIRTUAL_WINDOWS_VARIABLE, value, fingerprint);
        true
    }
}

impl VariableStore for ScriptState {
    fn virtual_window(&self, list_id: &str) -> Option<VirtualRange> {
        let range = self
            .variables
            .get(VIRTUAL_WINDOWS_VARIABLE)?
            .get(list_id)?
            .as_array()?;
        Some(VirtualRange {
            first: usize::try_from(range.first()?.as_u64()?).ok()?,
            last: usize::try_from(range.get(1)?.as_u64()?).ok()?,
            extent: range.get(2)?.as_f64()? as f32,
            spacers: range
                .get(3)
                .zip(range.get(4))
                .and_then(|(lead, trail)| Some((lead.as_f64()? as f32, trail.as_f64()? as f32))),
            columns: range
                .get(5)
                .and_then(Value::as_u64)
                .and_then(|columns| usize::try_from(columns).ok())
                .unwrap_or(1)
                .max(1),
        })
    }

    fn virtual_viewport_hint(&self) -> Option<f32> {
        self.virtual_viewport_hint
    }

    fn supports_virtual_windows(&self) -> bool {
        true
    }

    fn get(&self, name: &str) -> Option<Value> {
        if let Some(proxy) = self.proxies.get(name) {
            return Some((proxy.getter)());
        }
        self.variables.get(name).map(|value| value.as_ref().clone())
    }

    fn get_ref<'a>(&'a self, name: &str) -> Option<&'a Value> {
        if self.proxies.contains_key(name) {
            return None;
        }
        self.variables.get(name).map(Arc::as_ref)
    }

    fn keys(&self) -> Vec<String> {
        // Proxies may shadow local variables.
        let mut keys: Vec<String> = self.variables.keys().cloned().collect();
        for key in self.proxies.keys() {
            if !self.variables.contains_key(key) {
                keys.push(key.clone());
            }
        }
        keys
    }
}

// A lightweight proxy that forwards get/set operations to host-provided
// closures.
struct Proxy {
    getter: Box<dyn Fn() -> Value + Send + Sync + 'static>,
    setter: Option<Box<dyn Fn(Value) + Send + Sync + 'static>>,
}

impl Clone for ScriptState {
    fn clone(&self) -> Self {
        Self {
            variables: self.variables.clone(),
            dirty: self.dirty,
            proxies: HashMap::new(), // proxies are host-registered and not cloned
            host_value_fingerprints: self.host_value_fingerprints.clone(),
            snapshot_generation: self.snapshot_generation,
            cached_snapshot: Mutex::new(None),
            mutation_generation: self.mutation_generation,
            virtual_viewport_hint: self.virtual_viewport_hint,
        }
    }
}

impl fmt::Debug for ScriptState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptState")
            .field("variables", &self.variables)
            .field("dirty", &self.dirty)
            .field("proxies_count", &self.proxies.len())
            .finish()
    }
}

/// A `VariableStore` that combines script state with locale engine access.
///
/// The component host builds each instance's tree from one of these, so
/// translation lookups and localized-text misses go through the module's
/// translator.
pub struct LocaleBoundState<'state, 'locale> {
    state: &'state ScriptState,
    translator: ModuleTranslator<'locale>,
    localized_misses: Option<Arc<Mutex<Vec<LocalizedTextResolution>>>>,
}

impl<'state, 'locale> LocaleBoundState<'state, 'locale> {
    pub fn new(state: &'state ScriptState, translator: ModuleTranslator<'locale>) -> Self {
        Self {
            state,
            translator,
            localized_misses: None,
        }
    }

    pub fn with_localized_misses(
        state: &'state ScriptState,
        translator: ModuleTranslator<'locale>,
        localized_misses: Arc<Mutex<Vec<LocalizedTextResolution>>>,
    ) -> Self {
        Self {
            state,
            translator,
            localized_misses: Some(localized_misses),
        }
    }
}

impl VariableStore for LocaleBoundState<'_, '_> {
    fn get(&self, name: &str) -> Option<Value> {
        self.state.get(name)
    }

    fn get_ref<'b>(&'b self, name: &str) -> Option<&'b Value> {
        self.state.get_ref(name)
    }

    fn keys(&self) -> Vec<String> {
        self.state.keys()
    }

    fn virtual_window(&self, list_id: &str) -> Option<VirtualRange> {
        self.state.virtual_window(list_id)
    }

    fn virtual_viewport_hint(&self) -> Option<f32> {
        self.state.virtual_viewport_hint()
    }

    fn supports_virtual_windows(&self) -> bool {
        self.state.supports_virtual_windows()
    }

    fn translate(&self, key: &str) -> Option<String> {
        if let Some(text) = self.translator.translate(key) {
            return Some(text.to_owned());
        }
        let resolution = self.translator.resolve(key, None);
        if resolution.missing
            && let Some(localized_misses) = &self.localized_misses
        {
            let text = resolution.text.clone();
            localized_misses.lock().unwrap().push(resolution);
            return Some(text);
        }
        Some(resolution.text)
    }
}

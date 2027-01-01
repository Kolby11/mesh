use super::super::element_ref::{ElementAction, ElementMetricsStore};
use super::super::lookup::{lua_err, map_lua_error};
use super::super::state::ServiceContextState;
use super::super::{
    PublishedEvent, ScriptDiagnostic, ScriptDiagnosticCategory, ScriptError, ScriptInterfaceImport,
    ScriptOrigin, ScriptState,
};
use super::*;
use crate::policy::{ContextBudgetCounters, ExecutionGuard, ResourceBudget, RuntimePolicy};
use crate::pool;
use crate::storage::{ScopedStorage, StorageManager, StorageScope};
use crate::util::default_runtime_storage_root;
use mesh_core_capability::CapabilitySet;
use mesh_core_locale::{LocalizedTextResolution, ModuleTranslator, OwnedModuleTranslator};
use mesh_core_service::{InterfaceResolution, ResolvedServiceCatalog};
use mlua::{Lua, Table, Value as LuaValue};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

static NEXT_SCRIPT_CONTEXT_GENERATION: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);

/// The immutable-at-read boundary shared by `mesh.locale.current()` and the
/// module-scoped `mesh.i18n` library. The shell replaces this cell with one
/// translation snapshot so a script cannot observe a new locale alongside an
/// older catalog (or the reverse) between host calls.
#[derive(Debug, Clone)]
pub(super) struct LocaleCell {
    pub(super) resolver: Arc<OwnedModuleTranslator>,
}

impl Default for LocaleCell {
    fn default() -> Self {
        Self {
            resolver: Arc::new(OwnedModuleTranslator::new(
                "@mesh/unknown",
                "en",
                HashMap::new(),
                0,
            )),
        }
    }
}

/// A script execution context for one component instance.
///
/// Scripts run as-written, with no source preprocessing. Reactive state follows
/// the standard Lua module pattern: bare global assignments are exported and
/// synced to the template; `local` variables stay private.
#[derive(Debug)]
pub struct ScriptContext {
    pub module_id: String,
    /// Component identity owning this context. It is distinct from the
    /// installed module so embedded components remain diagnosable.
    pub component_id: String,
    /// Stable frontend instance identity used for correlated service-result
    /// delivery when several components share one Lua VM.
    pub instance_id: String,
    /// Monotonic identity for this compiled environment generation.
    pub generation: u64,
    pub capabilities: CapabilitySet,
    pub state: ScriptState,
    pub(super) optional_interfaces: Arc<HashSet<String>>,
    pub(super) luau_libraries: Arc<super::LuauLibraries>,
    pub(super) vm: Option<ScriptVm>,
    /// Optional surface-owned handle to the thread realm. Must be attached
    /// before the script is loaded so live bindings use the surface's handle.
    pub(super) shared_vm: Option<Lua>,
    /// Immutable policy and resource broker for the backing Luau realm.
    pub(super) realm_policy: RuntimePolicy,
    /// Per-context counters and soft heap ceiling derived from `realm_policy`
    /// so one component on the shared VM cannot starve sibling components.
    pub(super) budget: ResourceBudget,
    pub(super) env_table: Option<Table>,
    pub(super) callback_scope: Arc<()>,
    pub(super) callbacks: Mutex<super::callbacks::CallbackCache>,
    pub(super) callback_props: HashMap<String, (u64, mlua::Value)>,
    pub(super) initial_callback_props:
        std::collections::BTreeMap<mesh_core_elements::AttrKey, mesh_core_elements::HandlerTarget>,
    /// Scalar reactive globals, removed from the raw `_ENV` so every assignment
    /// passes through `__newindex`. Handler sync then consumes the write log
    /// instead of re-reading every unchanged scalar.
    pub(super) reactive_scalar_globals: Option<Table>,
    /// Compound globals moved out of `_ENV` while an effect runs, so its first
    /// read by name passes through `__index`; that read moves the global back.
    pub(super) observed_compound_globals: Option<Table>,
    /// Host globals no script code has read yet; the first read moves one
    /// into `_ENV`. See [`Self::seed_observed_context_global`].
    pub(super) unread_host_globals: Option<Table>,
    /// Lua array of the compound global names last moved for an effect, kept
    /// with its Rust copy so unchanged sets are not re-interned per run.
    pub(super) compound_global_names: Option<(Vec<String>, Table)>,
    pub(super) interface_catalog: Arc<ResolvedServiceCatalog>,
    pub(in crate::context) interface_bindings: HashMap<String, InterfaceResolution>,
    pub(super) shared_interface_bindings: Arc<Mutex<SharedInterfaceBindings>>,
    pub(super) interface_bindings_generation: u64,
    /// Global names present before user script execution (stdlib + host API).
    /// Sync skips these so only user-defined globals become reactive state.
    pub(super) builtin_globals: HashSet<String>,
    /// Keys from the first full globals walk after `load_script`. Later syncs
    /// use targeted `get` lookups instead of iterating the globals table.
    pub(super) user_global_keys: Vec<String>,
    /// Content fingerprints of compound globals as last synced, so an
    /// unchanged table skips the JSON conversion.
    pub(super) compound_global_fingerprints:
        HashMap<String, (u64, std::sync::Weak<serde_json::Value>)>,
    pub(super) pending_js_model: Option<super::javascript::PendingModel>,
    pub(super) user_global_key_set: HashSet<String>,
    pub(super) proxied_scalar_global_keys: HashSet<String>,
    /// Whether the one-time discovery walk ran. Separate from
    /// `user_global_keys.is_empty()`: handler-only scripts have no globals.
    pub(super) user_globals_discovered: bool,
    pub(super) assigned_global_keys: Arc<Mutex<HashSet<String>>>,
    pub(super) pending_assigned_global_keys: Arc<AtomicBool>,
    /// Public members whose values changed during the most recent Lua sync.
    /// Reuses its allocation across handler calls.
    pub(super) changed_public_members: Vec<String>,
    /// Per changed array member, the indices of the items that changed, or
    /// `None` once any write to it was not item-local (a resize, a type
    /// change, or a write recorded without comparison).
    pub(super) changed_list_items: HashMap<String, Option<Vec<usize>>>,
    /// Set after the first template evaluation. Before it, an empty dependency
    /// table means "unknown", not "expression-free", so writes stay conservative.
    pub(super) template_dependencies_ready: bool,
    pub(super) template_expression_cache: Mutex<TemplateExpressionCache>,
    pub(super) template_locals_tables: Mutex<super::template::TemplateLocalsCache>,
    pub(super) tracked_service_fields: Arc<Mutex<HashMap<String, HashSet<String>>>>,
    pub(super) subscribed_interface_events: Arc<Mutex<HashMap<String, HashMap<String, usize>>>>,
    pub(super) published_events: Vec<PublishedEvent>,
    pub(super) shared_published_events: Arc<Mutex<Vec<PublishedEvent>>>,
    pub(super) diagnostics: Vec<ScriptDiagnostic>,
    pub(super) shared_diagnostics: Arc<Mutex<Vec<ScriptDiagnostic>>>,
    pub(super) element_actions: Vec<ElementAction>,
    pub(super) shared_element_actions: Arc<Mutex<Vec<ElementAction>>>,
    pub(super) storage: Arc<Mutex<ScopedStorage>>,
    pub(super) tracked_storage_keys: Arc<Mutex<HashSet<String>>>,
    pub(super) changed_storage_keys: Arc<Mutex<HashSet<String>>>,
    pub(super) tracking_storage_reads: Arc<AtomicBool>,
    pub(super) pending_side_channels: Arc<AtomicBool>,
    pub(super) pending_redraw: Arc<AtomicBool>,
    /// Set when another instance touches this context through a live
    /// `bind:this` proxy; gates the expensive cross-instance resync.
    pub(super) live_binding_external_accessed: Arc<AtomicBool>,
    /// Fingerprint of the last metrics snapshot published to the refs store;
    /// shell paints commonly repeat geometry across frames.
    pub(super) last_element_metrics_fingerprint: Option<u64>,
    /// Rust-owned live element snapshots, for this context only: contexts of
    /// one realm may see different elements. Individual `refs.<name>` proxies
    /// lower only their requested entry into Lua and cache it for this version.
    pub(super) shared_element_metrics: Arc<Mutex<ElementMetricsStore>>,
    pub(super) cached_self_table: Option<Table>,
    /// Capability-filtered service snapshots for this component instance.
    /// Never lower the backing map into the shared Lua globals.
    pub(super) service_context_state: Arc<Mutex<ServiceContextState>>,
    /// Terminal results for correlated service-call tickets created by this
    /// context. The shell writes completions through the owning component;
    /// Luau ticket handles read this store without crossing the VM boundary.
    pub(super) service_call_completions: super::super::SharedServiceCallCompletions,
    /// The module-scoped locale and catalog snapshot currently visible to
    /// `mesh.locale.current()` and `mesh.i18n.t()`.
    pub(super) locale_cell: Arc<Mutex<LocaleCell>>,
    /// Structured missing-key observations from Luau and template consumers.
    /// The shell drains these into stable per-key diagnostics.
    pub(super) localized_misses: Arc<Mutex<Vec<LocalizedTextResolution>>>,
    /// Host-resolved per-layer prop values read by `props.source(name)` and
    /// `props.at(name, scope)`. Rust-owned so a republished `props` table
    /// keeps answering without copying the snapshot into Luau.
    pub(super) prop_layers: Arc<Mutex<serde_json::Value>>,
    /// Pending `task.delay` / `task.spawn` work owned by this instance.
    pub(super) tasks: super::tasks::SharedTaskQueue,
    /// The component file the script came from; `None` names the chunk by
    /// module id with lines counted from the script's first line.
    pub(super) origin: Option<Arc<ScriptOrigin>>,
    /// The last chunk line that belongs to the authored script; later lines
    /// hold the appended template-expression closures.
    pub(super) script_end_line: usize,
    pub(super) template_loop_variables: Vec<String>,
    pub(super) effects: Arc<Mutex<super::effects::EffectQueue>>,
    pub(super) effect_revision: Arc<std::sync::atomic::AtomicU64>,
    pub(super) effect_member_reads: Arc<Mutex<Option<HashSet<String>>>>,
    pub(super) tracking_effect_members: Arc<AtomicBool>,
    pub(super) clock_reads: Arc<Mutex<Option<(bool, bool)>>>,
    /// `computed(fn)` values, created with `_ENV`.
    pub(super) computeds: Option<Arc<super::computed::Computeds>>,
    /// Globals that hold a computed and have been published as state.
    pub(super) computed_global_names: HashSet<String>,
    /// Computed failures found while publishing, reported by the next
    /// [`Self::run_reactive_effects`].
    pub(super) computed_errors: Vec<ScriptError>,
    pub(super) live_binding_generations: std::cell::RefCell<HashMap<String, u64>>,
    /// Typed `mesh.shell` effects waiting for the shell to drain them.
    pub(super) shell_effects: super::shell_api::ShellEffectQueue,
    /// Surface IDs currently mounted in the active shell profile, if provided.
    pub(super) mounted_surfaces: Arc<Mutex<Option<HashSet<String>>>>,
}

impl Drop for ScriptContext {
    fn drop(&mut self) {
        self.flush_storage();
        self.release_pending_side_effects();
        self.uninit();
    }
}

impl ScriptContext {
    pub(super) fn lua(&self) -> &Lua {
        self.vm
            .as_ref()
            .expect("ScriptContext not initialized — call ensure_initialized first")
            .lua()
    }

    /// Attach the surface's handle so all of its component instances share one
    /// thread realm. No effect once the context is initialized.
    pub fn attach_shared_vm(&mut self, vm: &SurfaceVm) {
        if self.vm.is_some() {
            return;
        }
        self.shared_vm = Some(vm.handle());
        self.realm_policy = vm.policy();
        self.budget = self.realm_policy.new_context_budget();
        self.shell_effects = super::shell_api::ShellEffectQueue::new(self.budget.clone());
    }

    pub(super) fn begin_callback(&self) -> ExecutionGuard {
        self.budget
            .begin_context_callback(&self.realm_policy.budget(), self.lua())
    }

    /// Net heap bytes currently attributed to this component context on the
    /// shared Luau VM.
    pub fn attributed_heap_bytes(&self) -> u64 {
        self.budget.attributed_heap_bytes()
    }

    /// Start or stop exclusive callback CPU accounting. Each session starts at zero.
    pub fn set_cpu_profiling(&self, enabled: bool) {
        self.budget.set_profiling(enabled);
    }

    /// Point-in-time snapshot of this context's resource budget counters.
    pub fn budget_counters(&self) -> ContextBudgetCounters {
        self.budget.snapshot()
    }

    #[cfg(test)]
    pub(crate) fn context_budget(&self) -> ResourceBudget {
        self.budget.clone()
    }

    #[cfg(test)]
    pub(crate) fn set_context_budget_for_test(&mut self, budget: ResourceBudget) {
        assert!(
            self.vm.is_none(),
            "set_context_budget_for_test must be called before initialization"
        );
        self.budget = budget.clone();
        self.shell_effects = super::shell_api::ShellEffectQueue::new(budget);
    }

    pub(super) fn env(&self) -> &Table {
        self.env_table
            .as_ref()
            .expect("ScriptContext not initialized — call ensure_initialized first")
    }

    pub(super) fn proxy_scalar_global(&mut self, name: &str, value: LuaValue) -> mlua::Result<()> {
        self.env().raw_set(name, LuaValue::Nil)?;
        self.reactive_scalar_globals
            .as_ref()
            .expect("reactive scalar table initialized with _ENV")
            .raw_set(name, value)?;
        self.proxied_scalar_global_keys.insert(name.to_string());
        Ok(())
    }

    fn restore_proxied_scalars_to_env(&mut self) -> mlua::Result<()> {
        if self.proxied_scalar_global_keys.is_empty() {
            return Ok(());
        }
        let backing = self
            .reactive_scalar_globals
            .as_ref()
            .expect("reactive scalar table initialized with _ENV")
            .clone();
        let env = self.env().clone();
        for name in self.proxied_scalar_global_keys.drain() {
            let value = backing.raw_get::<LuaValue>(name.as_str())?;
            backing.raw_set(name.as_str(), LuaValue::Nil)?;
            if !matches!(value, LuaValue::Nil) {
                env.raw_set(name, value)?;
            }
        }
        Ok(())
    }

    pub(super) fn unproxy_scalar_global(
        &mut self,
        name: &str,
        value: LuaValue,
    ) -> mlua::Result<()> {
        self.reactive_scalar_globals
            .as_ref()
            .expect("reactive scalar table initialized with _ENV")
            .raw_set(name, LuaValue::Nil)?;
        if !matches!(value, LuaValue::Nil) {
            self.env().raw_set(name, value)?;
        }
        self.proxied_scalar_global_keys.remove(name);
        Ok(())
    }

    /// Create a new script context for a module.
    pub fn new(
        module_id: impl Into<String>,
        capabilities: CapabilitySet,
    ) -> Result<Self, ScriptError> {
        let module_id = module_id.into();
        Self::new_with_storage_scope_inner(
            module_id.clone(),
            module_id.clone(),
            module_id,
            capabilities,
            default_runtime_storage_root(),
        )
    }

    /// Create a frontend context whose durable storage is isolated to one
    /// concrete component instance.
    pub fn new_for_instance(
        module_id: impl Into<String>,
        component_id: impl Into<String>,
        instance_id: impl Into<String>,
        capabilities: CapabilitySet,
    ) -> Result<Self, ScriptError> {
        Self::new_with_storage_scope_inner(
            module_id.into(),
            component_id.into(),
            instance_id.into(),
            capabilities,
            default_runtime_storage_root(),
        )
    }

    #[cfg(test)]
    pub fn new_with_storage_root(
        module_id: impl Into<String>,
        capabilities: CapabilitySet,
        storage_root: impl Into<PathBuf>,
    ) -> Result<Self, ScriptError> {
        let module_id = module_id.into();
        Self::new_with_storage_scope_inner(
            module_id.clone(),
            module_id.clone(),
            module_id,
            capabilities,
            storage_root,
        )
    }

    /// Create a frontend context with instance-scoped storage beneath an explicit host root.
    ///
    /// Storage remains isolated by module, component and instance identity; the
    /// supplied root changes its location without granting additional capabilities.
    pub fn new_with_storage_scope(
        module_id: impl Into<String>,
        component_id: impl Into<String>,
        instance_id: impl Into<String>,
        capabilities: CapabilitySet,
        storage_root: impl Into<PathBuf>,
    ) -> Result<Self, ScriptError> {
        Self::new_with_storage_scope_inner(
            module_id.into(),
            component_id.into(),
            instance_id.into(),
            capabilities,
            storage_root,
        )
    }

    fn new_with_storage_scope_inner(
        module_id: String,
        component_id: String,
        instance_id: String,
        capabilities: CapabilitySet,
        storage_root: impl Into<PathBuf>,
    ) -> Result<Self, ScriptError> {
        let generation = NEXT_SCRIPT_CONTEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        let realm_policy = pool::thread_policy();
        let budget = realm_policy.new_context_budget();
        let storage =
            StorageManager::new_with_limit(storage_root.into(), realm_policy.storage_budget())
                .open(StorageScope::frontend(
                    module_id.clone(),
                    component_id.clone(),
                    instance_id.clone(),
                ));
        // The document loads when the script first uses `self.storage`, which
        // reports its diagnostics then.
        let storage_diagnostics = Vec::new();
        Ok(Self {
            module_id,
            component_id,
            instance_id,
            generation,
            capabilities,
            state: ScriptState::new(),
            optional_interfaces: Arc::new(HashSet::new()),
            luau_libraries: Arc::default(),
            vm: None,
            shared_vm: None,
            env_table: None,
            callback_scope: Arc::new(()),
            callbacks: Mutex::new(super::callbacks::CallbackCache::default()),
            callback_props: HashMap::new(),
            initial_callback_props: Default::default(),
            reactive_scalar_globals: None,
            observed_compound_globals: None,
            unread_host_globals: None,
            compound_global_names: None,
            interface_catalog: Arc::new(ResolvedServiceCatalog::default()),
            interface_bindings: HashMap::new(),
            shared_interface_bindings: Arc::new(Mutex::new(SharedInterfaceBindings::default())),
            interface_bindings_generation: 0,
            builtin_globals: HashSet::new(),
            user_global_keys: Vec::new(),
            compound_global_fingerprints: std::collections::HashMap::new(),
            pending_js_model: None,
            user_global_key_set: HashSet::new(),
            proxied_scalar_global_keys: HashSet::new(),
            user_globals_discovered: false,
            assigned_global_keys: Arc::new(Mutex::new(HashSet::new())),
            pending_assigned_global_keys: Arc::new(AtomicBool::new(false)),
            changed_public_members: Vec::new(),
            changed_list_items: HashMap::new(),
            template_dependencies_ready: false,
            template_expression_cache: Mutex::new(TemplateExpressionCache::default()),
            template_locals_tables: Mutex::default(),
            tracked_service_fields: Arc::new(Mutex::new(HashMap::new())),
            subscribed_interface_events: Arc::new(Mutex::new(HashMap::new())),
            published_events: Vec::new(),
            shared_published_events: Arc::new(Mutex::new(Vec::new())),
            diagnostics: storage_diagnostics,
            shared_diagnostics: Arc::new(Mutex::new(Vec::new())),
            element_actions: Vec::new(),
            shared_element_actions: Arc::new(Mutex::new(Vec::new())),
            storage: Arc::new(Mutex::new(storage)),
            tracked_storage_keys: Arc::new(Mutex::new(HashSet::new())),
            changed_storage_keys: Arc::new(Mutex::new(HashSet::new())),
            tracking_storage_reads: Arc::new(AtomicBool::new(false)),
            pending_side_channels: Arc::new(AtomicBool::new(false)),
            pending_redraw: Arc::new(AtomicBool::new(false)),
            live_binding_external_accessed: Arc::new(AtomicBool::new(false)),
            last_element_metrics_fingerprint: None,
            shared_element_metrics: Arc::new(Mutex::new(ElementMetricsStore::default())),
            cached_self_table: None,
            service_context_state: Arc::new(Mutex::new(ServiceContextState::default())),
            service_call_completions: Default::default(),
            locale_cell: Arc::new(Mutex::new(LocaleCell::default())),
            localized_misses: Arc::new(Mutex::new(Vec::new())),
            prop_layers: Arc::new(Mutex::new(serde_json::Value::Null)),
            tasks: Arc::default(),
            origin: None,
            script_end_line: 0,
            template_loop_variables: Vec::new(),
            effects: Arc::default(),
            effect_revision: Arc::default(),
            effect_member_reads: Arc::default(),
            tracking_effect_members: Arc::default(),
            clock_reads: Arc::default(),
            computeds: None,
            computed_global_names: HashSet::new(),
            computed_errors: Vec::new(),
            live_binding_generations: std::cell::RefCell::default(),
            shell_effects: super::shell_api::ShellEffectQueue::new(budget.clone()),
            mounted_surfaces: Arc::default(),
            budget,
            realm_policy,
        })
    }

    pub fn set_interface_catalog(&mut self, catalog: impl Into<Arc<ResolvedServiceCatalog>>) {
        self.interface_catalog = catalog.into();
    }

    pub fn set_optional_interfaces(&mut self, interfaces: HashSet<String>) {
        self.optional_interfaces = Arc::new(interfaces);
    }

    pub fn set_mounted_surfaces(&mut self, surfaces: impl IntoIterator<Item = String>) {
        *self.mounted_surfaces.lock().unwrap() = Some(surfaces.into_iter().collect());
    }

    /// Library roots `require` may load from. Set before the script loads.
    pub fn set_luau_libraries(&mut self, libraries: impl Into<Arc<super::LuauLibraries>>) {
        self.luau_libraries = libraries.into();
    }

    /// Replace the compatibility catalog behind `mesh.i18n.t()`. Existing
    /// Luau handles share the cell, so a locale switch takes effect immediately.
    pub fn set_i18n_translations(&mut self, translations: HashMap<String, String>) {
        let mut cell = self.locale_cell.lock().unwrap();
        let entries = translations
            .into_iter()
            .map(|(key, value)| (key, mesh_core_locale::CatalogEntry::Text(value)))
            .collect();
        cell.resolver = Arc::new(OwnedModuleTranslator::new(
            self.module_id.clone(),
            "en",
            entries,
            0,
        ));
    }

    /// Replace the catalog behind `mesh.i18n.t()` with the owning module's
    /// scoped translator snapshot.
    pub fn set_i18n_translator(&mut self, translator: &ModuleTranslator<'_>) {
        self.set_shared_i18n_translator(Arc::new(translator.owned()));
    }

    /// Replace the scoped catalog with a shared immutable translator snapshot.
    pub fn set_shared_i18n_translator(&mut self, translator: Arc<OwnedModuleTranslator>) {
        self.invalidate_reactive_effects();
        self.locale_cell.lock().unwrap().resolver = translator;
        // Template expressions containing t(...) can otherwise remain in the
        // pure-member cache when the script members themselves did not change.
        // A locale/catalog replacement changes their result even when all
        // referenced public values are identical.
        self.clear_template_expression_cache();
    }

    /// Shared sink used by template evaluation while the Rust state snapshot
    /// is being rendered. It keeps template and Luau misses on one path.
    pub fn localized_misses_handle(&self) -> Arc<Mutex<Vec<LocalizedTextResolution>>> {
        Arc::clone(&self.localized_misses)
    }

    pub fn drain_localized_misses(&mut self) -> Vec<LocalizedTextResolution> {
        self.localized_misses.lock().unwrap().drain(..).collect()
    }

    /// Clone the thread VM, create a per-component `_ENV`, install host APIs,
    /// and populate `builtin_globals`. Idempotent.
    pub(super) fn ensure_initialized(&mut self) -> Result<(), ScriptError> {
        if self.vm.is_some() {
            return Ok(());
        }
        let vm = ScriptVm(self.shared_vm.clone().unwrap_or_else(pool::thread_vm));
        let lua = vm.lua();

        // Per-component _ENV with __index = globals() fallthrough.
        let env = lua.create_table().map_err(lua_err)?;
        let meta = lua.create_table().map_err(lua_err)?;
        let reactive_scalar_globals = lua.create_table().map_err(lua_err)?;
        let reactive_scalar_reads = reactive_scalar_globals.clone();
        let observed_compound_globals = lua.create_table().map_err(lua_err)?;
        let observed_reads = observed_compound_globals.clone();
        let observed_env = env.clone();
        let unread_host_globals = lua.create_table().map_err(lua_err)?;
        let host_reads = unread_host_globals.clone();
        let fallback_globals = lua.globals();
        let effect_member_reads = Arc::clone(&self.effect_member_reads);
        let tracking_effect_members = Arc::clone(&self.tracking_effect_members);
        let computeds = self.new_computeds(&env, &observed_compound_globals);
        let index_computeds = computeds.clone();
        meta.set(
            "__index",
            // The VM supplies the receiver, but we never inspect it. mlua's
            // bool conversion reads truthiness directly without pinning a table.
            lua.create_function(move |lua, (_, key): (bool, mlua::String)| {
                let name = key.to_str()?;
                if tracking_effect_members.load(Ordering::Acquire)
                    && let Some(reads) = effect_member_reads.lock().unwrap().as_mut()
                    && !reads.contains(&*name)
                {
                    reads.insert(name.to_owned());
                }
                let value = reactive_scalar_reads.raw_get::<LuaValue>(&key)?;
                if !matches!(value, LuaValue::Nil) {
                    return Ok(value);
                }
                if let Some(id) = index_computeds.global(&name) {
                    return index_computeds.read(lua, id);
                }
                let value = observed_reads.raw_get::<LuaValue>(&key)?;
                if !matches!(value, LuaValue::Nil) {
                    if tracking_effect_members.load(Ordering::Acquire) {
                        // The read is recorded; later reads in this run are raw.
                        observed_reads.raw_set(&key, LuaValue::Nil)?;
                        observed_env.raw_set(&key, &value)?;
                    }
                    return Ok(value);
                }
                let value = host_reads.raw_get::<LuaValue>(&key)?;
                if !matches!(value, LuaValue::Nil) {
                    host_reads.raw_set(&key, LuaValue::Nil)?;
                    observed_env.raw_set(&key, &value)?;
                    return Ok(value);
                }
                fallback_globals.get::<LuaValue>(&key)
            })
            .map_err(lua_err)?,
        )
        .map_err(lua_err)?;
        let assigned_global_keys = Arc::clone(&self.assigned_global_keys);
        let pending_assigned_global_keys = Arc::clone(&self.pending_assigned_global_keys);
        let reactive_scalar_writes = reactive_scalar_globals.clone();
        let observed_writes = observed_compound_globals.clone();
        let tracking_effect_writes = Arc::clone(&self.tracking_effect_members);
        let newindex_computeds = computeds.clone();
        meta.set(
            "__newindex",
            lua.create_function(move |_, (table, key, value): (Table, String, LuaValue)| {
                if let Some(id) = newindex_computeds.handle_id(&value) {
                    newindex_computeds.register_global(&key, id?)?;
                    reactive_scalar_writes.raw_set(key.as_str(), LuaValue::Nil)?;
                    return table.raw_set(key, LuaValue::Nil);
                }
                newindex_computeds.check_write(&key)?;
                newindex_computeds.invalidate_member(&key);
                if !key.starts_with("__") {
                    assigned_global_keys.lock().unwrap().insert(key.clone());
                    pending_assigned_global_keys.store(true, Ordering::Release);
                }
                if !matches!(
                    reactive_scalar_writes.raw_get::<LuaValue>(key.as_str())?,
                    LuaValue::Nil
                ) {
                    reactive_scalar_writes.raw_set(key, value)
                } else {
                    if tracking_effect_writes.load(Ordering::Acquire) {
                        observed_writes.raw_set(key.as_str(), LuaValue::Nil)?;
                    }
                    table.raw_set(key, value)
                }
            })
            .map_err(lua_err)?,
        )
        .map_err(lua_err)?;
        env.set_metatable(Some(meta)).map_err(lua_err)?;

        self.vm = Some(vm);
        self.env_table = Some(env.clone());
        self.reactive_scalar_globals = Some(reactive_scalar_globals);
        self.observed_compound_globals = Some(observed_compound_globals);
        self.unread_host_globals = Some(unread_host_globals);
        self.computeds = Some(Arc::new(computeds.clone()));

        // Install the host API into the per-component env table.
        self.install_host_api(&env)?;

        // Snapshot env_table after host-api install. Stdlib keys live on
        // globals, so only host API and later script globals appear here.
        self.builtin_globals = env
            .pairs::<String, LuaValue>()
            .filter_map(|result| result.ok().map(|(key, _)| key))
            .collect();
        computeds.set_builtins(&self.builtin_globals);
        self.assigned_global_keys.lock().unwrap().clear();
        self.pending_assigned_global_keys
            .store(false, Ordering::Release);
        self.template_dependencies_ready = false;
        *self.template_expression_cache.lock().unwrap() = TemplateExpressionCache::default();

        Ok(())
    }

    /// Tear down this context's `_ENV` graph. ScriptContext methods must not be
    /// called afterward without a subsequent `ensure_initialized()`.
    pub fn uninit(&mut self) {
        self.callback_scope = Arc::new(());
        *self.template_locals_tables.get_mut().unwrap() = Default::default();
        *self.callbacks.get_mut().unwrap() = super::callbacks::CallbackCache::default();
        self.callback_props.clear();
        self.initial_callback_props.clear();
        self.clear_reactive_effects();
        self.clear_computeds();
        self.computeds = None;
        self.live_binding_generations.borrow_mut().clear();
        self.tasks.lock().unwrap().clear();
        self.cached_self_table = None;
        self.service_context_state.lock().unwrap().clear();
        self.service_call_completions.lock().unwrap().clear();
        *self.locale_cell.lock().unwrap() = LocaleCell::default();
        self.localized_misses.lock().unwrap().clear();
        if let Some(env) = self.env_table.take() {
            super::super::proxy::clear_event_channels(&env);
            // One realm per thread, so sever the _ENV graph explicitly to make
            // host callbacks and script closures collectible. Errors are
            // ignored: uninit also runs from Drop, which cannot report them.
            let _ = env.clear();
            let _ = env.set_metatable(None);
        }
        if let Some(globals) = self.reactive_scalar_globals.take() {
            let _ = globals.clear();
        }
        if let Some(observed) = self.observed_compound_globals.take() {
            let _ = observed.clear();
        }
        if let Some(unread) = self.unread_host_globals.take() {
            let _ = unread.clear();
        }
        self.compound_global_names = None;
        self.builtin_globals.clear();
        self.user_global_keys.clear();
        self.user_global_key_set.clear();
        self.proxied_scalar_global_keys.clear();
        self.user_globals_discovered = false;
        self.compound_global_fingerprints.clear();
        self.pending_js_model = None;
        self.last_element_metrics_fingerprint = None;
        self.assigned_global_keys.lock().unwrap().clear();
        self.pending_assigned_global_keys
            .store(false, Ordering::Release);
        self.template_dependencies_ready = false;
        *self.template_expression_cache.lock().unwrap() = TemplateExpressionCache::default();
        self.clear_subscribed_interface_events();
        self.budget.reset_attributed_heap();
        self.vm = None;
    }

    /// Name the script's chunk after its file and number its lines as file
    /// lines, and locate template expressions, for the next component load.
    pub fn set_script_origin(&mut self, origin: ScriptOrigin) {
        self.origin = Some(Arc::new(origin));
    }

    fn chunk_name(&self) -> String {
        match &self.origin {
            Some(origin) => format!("@{}", origin.name),
            None => self.module_id.clone(),
        }
    }

    /// Prefix a failing template expression's error with the expression's
    /// file position. Locations Luau reported inside the appended expression
    /// closures mean nothing to the author: the first is dropped from the
    /// message and traceback lines naming one are removed. Locations inside
    /// the script, in a function the expression called, are kept.
    pub(super) fn locate_template_expression_error(
        &self,
        expression: &str,
        error: ScriptError,
    ) -> ScriptError {
        let (ScriptError::LuaError(message), Some(origin)) = (&error, &self.origin) else {
            return error;
        };
        let chunk = format!("{}:", origin.name);
        // The byte range of the first `<chunk>:<line>: ` naming an appended line.
        let appended_location = |text: &str| {
            text.match_indices(&chunk).find_map(|(at, _)| {
                let rest = &text[at + chunk.len()..];
                let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                let line = rest[..digits].parse::<usize>().ok()?;
                (line > self.script_end_line).then(|| {
                    let colon = usize::from(rest[digits..].starts_with(':'));
                    let space = usize::from(rest[digits + colon..].starts_with(' '));
                    at..at + chunk.len() + digits + colon + space
                })
            })
        };
        let mut lines = message.lines();
        let first = lines.next().unwrap_or_default();
        let mut cleaned = match appended_location(first) {
            Some(range) => format!("{}{}", &first[..range.start], &first[range.end..]),
            None => first.to_owned(),
        };
        for line in lines.filter(|line| appended_location(line).is_none()) {
            cleaned.push('\n');
            cleaned.push_str(line);
        }
        ScriptError::LuaError(match origin.expression_positions.get(expression.trim()) {
            Some((line, column)) => format!("{}:{line}:{column}: {cleaned}", origin.name),
            None => cleaned,
        })
    }

    /// Execute a script and seed reactive state from its top-level globals.
    pub fn load_script(&mut self, source: &str) -> Result<(), ScriptError> {
        self.load_script_with_interface_imports(source, &[])
    }

    /// Check the active contract policy for a service-state read. This is the
    /// same resolved binding used by `require` and keeps shell-side cached
    /// payload delivery from falling back to interface-name conventions.
    pub fn can_read_service_interface(&self, interface: &str) -> bool {
        let canonical = if interface.contains('.') {
            std::borrow::Cow::Borrowed(interface)
        } else {
            std::borrow::Cow::Owned(crate::host_api::InterfaceProxy::canonical_name(interface))
        };
        match self
            .interface_catalog
            .binding(&canonical, None)
            .and_then(|binding| binding.contract.as_deref())
        {
            Some(contract) => {
                crate::host_api::InterfaceProxy::can_read_compiled(&self.capabilities, contract)
            }
            None => crate::host_api::InterfaceProxy::can_read(&self.capabilities, &canonical),
        }
    }

    /// Check the resolved contract policy for an interface-event subscription.
    /// Event delivery intentionally has its own capability decision: an
    /// event-only consumer may receive the event payload, but it must not make
    /// the service state snapshot available to that context.
    pub fn can_subscribe_service_event(&self, interface: &str, event: &str) -> bool {
        let canonical = crate::host_api::InterfaceProxy::canonical_name(interface);
        let resolution = self.interface_catalog.resolve(&canonical, None);
        resolution.contract.as_ref().map_or(true, |contract| {
            crate::host_api::InterfaceProxy::can_subscribe_contract_event(
                &self.capabilities,
                contract,
                event,
            )
        })
    }

    /// Drop queued events and element actions and return their reserved
    /// side-effect budget to the realm. The realm outlives this context, so
    /// anything still queued at reload or teardown must be released here.
    fn release_pending_side_effects(&mut self) {
        self.shell_effects.drain();
        let published_event_count = self.published_events.len();
        let published_event_bytes = self
            .published_events
            .iter()
            .map(PublishedEvent::queued_output_bytes)
            .sum();
        self.published_events.clear();
        crate::operation::release_side_effect(
            &self.budget,
            published_event_count,
            published_event_bytes,
        );
        let element_action_count = self.element_actions.len();
        let element_action_bytes = self
            .element_actions
            .iter()
            .map(ElementAction::queued_output_bytes)
            .sum();
        self.element_actions.clear();
        crate::operation::release_side_effect(
            &self.budget,
            element_action_count,
            element_action_bytes,
        );
        let (published_event_count, published_event_bytes) = {
            let mut published_events = self.shared_published_events.lock().unwrap();
            let count = published_events.len();
            let bytes = published_events
                .iter()
                .map(PublishedEvent::queued_output_bytes)
                .sum();
            published_events.clear();
            (count, bytes)
        };
        crate::operation::release_side_effect(
            &self.budget,
            published_event_count,
            published_event_bytes,
        );
        let (element_action_count, element_action_bytes) = {
            let mut element_actions = self.shared_element_actions.lock().unwrap();
            let count = element_actions.len();
            let bytes = element_actions
                .iter()
                .map(ElementAction::queued_output_bytes)
                .sum();
            element_actions.clear();
            (count, bytes)
        };
        crate::operation::release_side_effect(
            &self.budget,
            element_action_count,
            element_action_bytes,
        );
    }

    /// Load a script source after installing explicit interface imports as Lua globals.
    pub fn load_script_with_interface_imports(
        &mut self,
        source: &str,
        imports: &[ScriptInterfaceImport],
    ) -> Result<(), ScriptError> {
        self.ensure_initialized()?;
        self.set_callback_props(&std::collections::BTreeMap::new())?;
        self.callback_scope = Arc::new(());
        *self.callbacks.get_mut().unwrap() = super::callbacks::CallbackCache::default();

        self.restore_proxied_scalars_to_env().map_err(lua_err)?;
        self.clear_reactive_effects();
        self.clear_computeds();
        self.tasks.lock().unwrap().clear();
        super::super::proxy::clear_event_channels(self.env());
        self.live_binding_generations.borrow_mut().clear();
        self.interface_bindings.clear();
        self.user_global_keys.clear();
        self.user_global_key_set.clear();
        self.user_globals_discovered = false;
        self.compound_global_fingerprints.clear();
        self.pending_js_model = None;
        self.assigned_global_keys.lock().unwrap().clear();
        self.pending_assigned_global_keys
            .store(false, Ordering::Release);
        self.template_dependencies_ready = false;
        *self.template_expression_cache.lock().unwrap() = TemplateExpressionCache::default();
        {
            let mut shared_interface_bindings = self.shared_interface_bindings.lock().unwrap();
            shared_interface_bindings.bindings.clear();
            shared_interface_bindings.generation =
                shared_interface_bindings.generation.wrapping_add(1);
            self.interface_bindings_generation = shared_interface_bindings.generation;
        }
        self.release_pending_side_effects();
        self.service_call_completions.lock().unwrap().clear();
        self.shared_diagnostics.lock().unwrap().clear();
        self.localized_misses.lock().unwrap().clear();
        self.changed_storage_keys.lock().unwrap().clear();
        self.pending_side_channels.store(false, Ordering::Release);
        self.clear_tracked_service_fields();
        self.clear_subscribed_interface_events();
        self.clear_tracked_storage_keys();
        self.install_interface_imports(imports)?;
        self.template_expression_cache
            .lock()
            .unwrap()
            .handles
            .clear();
        let callbacks = self.initial_callback_props.clone();
        self.set_callback_props(&callbacks)?;
        let guard = self.begin_callback();
        let bytecode = crate::policy::cached_bytecode(source);
        let chunk = match &bytecode {
            Some(bytecode) => self
                .lua()
                .load(&bytecode[..])
                .set_mode(mlua::ChunkMode::Binary),
            None => self.lua().load(source),
        };
        let loaded = chunk
            .set_name(self.chunk_name())
            .set_environment(self.env().clone())
            .exec()
            .map_err(map_lua_error)
            .and_then(|()| guard.finish().map_err(ScriptError::ResourceLimit));
        if let Err(error) = loaded {
            self.clear_reactive_effects();
            self.clear_computeds();
            self.tasks.lock().unwrap().clear();
            super::super::proxy::clear_event_channels(self.env());
            self.clear_subscribed_interface_events();
            self.release_pending_side_effects();
            return Err(error);
        }
        self.set_callback_props(&callbacks)?;
        self.sync_state_from_lua();
        if self.env().raw_get::<mlua::Function>("render").is_ok()
            && self
                .env()
                .raw_get::<Table>("__mesh_template_expressions")
                .is_ok()
        {
            self.diagnostics.push(ScriptDiagnostic {
                module_id: self.module_id.clone(),
                category: ScriptDiagnosticCategory::Lifecycle,
                interface: "render".into(),
                requested_version: None,
                reason: "render() is no longer scheduled; derive values in template expressions and register side effects with effect(fn)".into(),
            });
        }
        tracing::debug!("loaded script for module {}", self.module_id);
        Ok(())
    }

    /// Compile and execute Luau source.
    pub fn compile_and_execute(
        &mut self,
        source: &str,
        imports: &[ScriptInterfaceImport],
    ) -> Result<(), ScriptError> {
        self.load_script_with_interface_imports(source, imports)
    }

    /// Names bound by the template's `{#for}` blocks. A template expression
    /// naming one resolves to the loop value even when the script declares a
    /// local of that name. Set before the component executes.
    pub fn set_template_loop_variables(&mut self, names: Vec<String>) {
        self.template_loop_variables = names;
    }

    pub fn compile_and_execute_component(
        &mut self,
        source: &str,
        imports: &[ScriptInterfaceImport],
        template_expressions: &[String],
    ) -> Result<(), ScriptError> {
        let compiled = template_expressions
            .iter()
            .map(|expression| {
                mesh_core_expression::compile_expression(expression)
                    .map_err(|error| ScriptError::LuaError(error.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.compile_and_execute_component_with_compiled(source, imports, &compiled)
    }

    /// Populate the shared Luau bytecode cache without creating a VM or
    /// executing module code. Syntax errors remain the mount's responsibility.
    pub fn prepare_component_bytecode(
        source: &str,
        first_line: usize,
        template_expressions: &[mesh_core_expression::SharedCompiledExpression],
        loop_variables: &[String],
    ) {
        let combined = component_source_with_compiled_template_expressions(
            source,
            first_line,
            template_expressions,
            loop_variables,
        );
        let _ = crate::policy::cached_bytecode(&combined);
    }

    pub fn compile_and_execute_component_with_compiled(
        &mut self,
        source: &str,
        imports: &[ScriptInterfaceImport],
        template_expressions: &[mesh_core_expression::SharedCompiledExpression],
    ) -> Result<(), ScriptError> {
        let first_line = self.origin.as_ref().map_or(1, |origin| origin.first_line);
        self.script_end_line = first_line + source.matches('\n').count();
        let source = component_source_with_compiled_template_expressions(
            source,
            first_line,
            template_expressions,
            &self.template_loop_variables,
        );
        self.load_script_with_interface_imports(&source, imports)?;
        let guard = self.begin_callback();
        install_template_expressions(self.lua(), self.env(), template_expressions)
            .map_err(map_lua_error)?;
        guard.finish().map_err(ScriptError::ResourceLimit)?;
        self.template_expression_cache
            .lock()
            .unwrap()
            .handles
            .clear();
        Ok(())
    }
}

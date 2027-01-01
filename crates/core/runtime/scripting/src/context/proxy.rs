use super::PublishedEvent;
use super::state::ServiceContextState;
use crate::operation::reserve_side_effect;
use crate::policy::ResourceBudget;
use mesh_core_capability::CapabilitySet;
pub(super) use mesh_core_service::service_name_from_interface;
use mesh_core_service::{CompiledContract, CompiledField, InterfaceContract, InterfaceResolution};
use mlua::{Function, Lua, LuaSerdeExt, Table, Value as LuaValue};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

// Backend-owned CallId is intentionally kept in mesh-core-backend, which
// already depends on this crate. Reserve the high half of the u64 transport
// space for frontend-issued IDs so the shell can preserve the same identity
// without introducing a scripting/backend dependency cycle.
static NEXT_SERVICE_CALL_ID: AtomicU64 = AtomicU64::new(1 << 63);

/// The compiled argument types of one contract method.
struct MethodSignature {
    args: Arc<[CompiledField]>,
    required: usize,
    /// Whether the proxy's holder may call the method, decided once when the
    /// proxy is acquired (D3); calls then only check their arguments.
    granted: bool,
}

impl MethodSignature {
    fn new(args: &Arc<[CompiledField]>, granted: bool) -> Self {
        // Arguments are positional, so every position up to the last
        // required one must be supplied, optional or not.
        let required = args
            .iter()
            .rposition(|argument| !argument.type_expr.optional)
            .map_or(0, |last_required| last_required + 1);
        Self {
            args: Arc::clone(args),
            required,
            granted,
        }
    }
}

/// Byte length of `{"channel":<channel>,"payload":<payload>}` as
/// `serde_json` would serialize it, counted without building the envelope.
fn envelope_json_len(channel: &str, payload: &Value) -> serde_json::Result<usize> {
    Ok(r#"{"channel":,"payload":}"#.len()
        + mesh_core_runtime::json_encoded_len(&Value::from(channel))
        + mesh_core_runtime::json_encoded_len(payload))
}

pub(super) fn create_interface_proxy(
    lua: &Lua,
    scope: &Table,
    resolution: InterfaceResolution,
    source_module_id: String,
    source_instance_id: String,
    source_capabilities: CapabilitySet,
    service_context_state: Arc<Mutex<ServiceContextState>>,
    service_call_completions: super::SharedServiceCallCompletions,
    tracked_service_fields: Arc<Mutex<HashMap<String, HashSet<String>>>>,
    subscribed_interface_events: Arc<Mutex<HashMap<String, HashMap<String, usize>>>>,
    published_events: Arc<Mutex<Vec<PublishedEvent>>>,
    pending_side_channels: Arc<AtomicBool>,
    resources: ResourceBudget,
) -> mlua::Result<Table> {
    let features = FeatureGate {
        member_features: resolution
            .compiled_contract
            .as_ref()
            .map(|contract| Arc::clone(&contract.member_features))
            .unwrap_or_default(),
        enabled: if resolution.provider.is_some() {
            Arc::clone(&resolution.feature_negotiation.enabled)
        } else {
            Arc::from([])
        },
    };
    create_service_proxy(
        lua,
        scope,
        features,
        service_name_from_interface(&resolution.requested),
        resolution.contract,
        resolution.compiled_contract,
        resolution.requested,
        source_module_id,
        source_instance_id,
        source_capabilities,
        service_context_state,
        service_call_completions,
        tracked_service_fields,
        subscribed_interface_events,
        published_events,
        pending_side_channels,
        resources,
    )
}

/// Which contract features the bound provider supplies. Members of other
/// features are absent: methods fail without dispatch and state reads nil.
#[derive(Clone)]
struct FeatureGate {
    member_features: Arc<HashMap<String, String>>,
    enabled: Arc<[String]>,
}

impl FeatureGate {
    fn supports(&self, feature: &str) -> bool {
        self.enabled.iter().any(|enabled| enabled == feature)
    }

    /// The unsupported feature gating `member`, if any.
    fn unsupported(&self, member: &str) -> Option<&str> {
        self.member_features
            .get(member)
            .map(String::as_str)
            .filter(|feature| !self.supports(feature))
    }
}

fn create_service_proxy(
    lua: &Lua,
    scope: &Table,
    features: FeatureGate,
    service_name: String,
    contract: Option<Arc<InterfaceContract>>,
    compiled: Option<Arc<CompiledContract>>,
    interface_name: String,
    source_module_id: String,
    source_instance_id: String,
    source_capabilities: CapabilitySet,
    service_context_state: Arc<Mutex<ServiceContextState>>,
    service_call_completions: super::SharedServiceCallCompletions,
    tracked_service_fields: Arc<Mutex<HashMap<String, HashSet<String>>>>,
    subscribed_interface_events: Arc<Mutex<HashMap<String, HashMap<String, usize>>>>,
    published_events: Arc<Mutex<Vec<PublishedEvent>>>,
    pending_side_channels: Arc<AtomicBool>,
    resources: ResourceBudget,
) -> mlua::Result<Table> {
    let proxy = lua.create_table()?;
    // Method closures use this private marker to distinguish a Lua colon-call
    // on the proxy from a legitimate table-valued first argument.
    proxy.set("__mesh_interface_proxy", true)?;
    let meta = lua.create_table()?;

    let methods: Arc<[mesh_core_service::InterfaceMethod]> = compiled
        .as_ref()
        .map(|compiled| Arc::clone(&compiled.methods))
        .unwrap_or_else(|| Arc::from([]));
    let interface_name = contract
        .as_ref()
        .map(|c| c.interface.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or(interface_name);
    let absent_state = Arc::new(absent_service_state(contract.as_deref()));
    let state_proxy = create_service_state_proxy(
        lua,
        service_name.clone(),
        Arc::clone(&service_context_state),
        Arc::clone(&tracked_service_fields),
        Arc::clone(&absent_state),
        features.clone(),
    )?;
    let events_proxy = create_events_proxy(
        lua,
        scope,
        &service_name,
        contract
            .as_ref()
            .map(|contract| {
                contract
                    .events
                    .iter()
                    .map(|event| event.name.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
        Arc::clone(&subscribed_interface_events),
        contract.clone(),
        source_capabilities.clone(),
    )?;
    let state_for_index = state_proxy.clone();
    let events_for_index = events_proxy.clone();
    let event_names = contract
        .as_ref()
        .map(|contract| {
            contract
                .events
                .iter()
                .map(|event| event.name.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let method_names = methods
        .iter()
        .map(|method| method.name.clone())
        .collect::<HashSet<_>>();
    let state_field_names = contract
        .as_ref()
        .map(|contract| {
            contract
                .state_fields
                .iter()
                .map(|field| field.name.clone())
                .collect::<HashSet<_>>()
        })
        .unwrap_or_default();

    let method_signatures = compiled
        .iter()
        .flat_map(|compiled| compiled.schemas.methods.iter().zip(compiled.methods.iter()))
        .map(|(schema, method)| {
            let granted = contract.as_deref().is_some_and(|contract| {
                crate::operation::method_capabilities_granted(&source_capabilities, contract, method)
            });
            (
                schema.name.clone(),
                Arc::new(MethodSignature::new(&schema.args, granted)),
            )
        })
        .collect::<HashMap<_, _>>();

    // Served from `__index` rather than stored on the table, so the proxy's
    // raw contents stay what Luau scripts already see.
    let snapshot = service_snapshot_function(
        lua,
        contract.as_deref(),
        &features,
        &service_name,
        &service_context_state,
        &tracked_service_fields,
        &absent_state,
    )?;

    let contract_for_index = contract.clone();
    let index_scope = scope.clone();
    meta.set(
        "__index",
        lua.create_function(move |lua, (proxy_table, key): (Table, String)| {
            if key == "state" {
                return Ok(LuaValue::Table(state_for_index.clone()));
            }
            if key == "events" {
                return Ok(LuaValue::Table(events_for_index.clone()));
            }
            if key == SNAPSHOT_MEMBER {
                return Ok(LuaValue::Function(snapshot.clone()));
            }
            if key == mesh_core_service::SUPPORTS_MEMBER {
                let features = features.clone();
                let function = lua.create_function(move |_, args: mlua::Variadic<LuaValue>| {
                    let offset = consume_self_arg(&args)?;
                    match args.get(offset) {
                        Some(LuaValue::String(name)) => Ok(features.supports(&name.to_str()?)),
                        _ => Err(mlua::Error::runtime("supports expects a feature name")),
                    }
                })?;
                proxy_table.raw_set(key.as_str(), function.clone())?;
                return Ok(LuaValue::Function(function));
            }
            if let Some(feature) = features.unsupported(&key)
                && !event_names.iter().any(|name| name == &key)
            {
                if !methods.iter().any(|method| method.name == key) {
                    return Ok(LuaValue::Nil);
                }
                let message = format!("{interface_name} provider does not support feature '{feature}'");
                let function = lua.create_function(move |lua, _: mlua::Variadic<LuaValue>| {
                    command_result_table(lua, false, false, Some(&message)).map(LuaValue::Table)
                })?;
                proxy_table.raw_set(key.as_str(), function.clone())?;
                return Ok(LuaValue::Function(function));
            }
            if event_names.iter().any(|name| name == &key)
                && !method_names.contains(&key)
                && !state_field_names.contains(&key)
            {
                let event_allowed = contract_for_index.as_ref().map_or(true, |contract| {
                    crate::host_api::InterfaceProxy::can_subscribe_contract_event(
                        &source_capabilities,
                        contract,
                        &key,
                    )
                });
                return interface_event_channel(
                    lua,
                    &index_scope,
                    &service_name,
                    &key,
                    Some(Arc::clone(&subscribed_interface_events)),
                    event_allowed,
                )
                .map(LuaValue::Table);
            }
            // Case A: known contract method — dispatch as a service command.
            if let Some(method) = methods.iter().find(|m| m.name == key) {
                let method_contract = compiled.clone();
                let method = method.clone();
                let signature = Arc::clone(
                    method_signatures
                        .get(&key)
                        .expect("signature for every contract method"),
                );
                let iface = interface_name.clone();
                let events = Arc::clone(&published_events);
                let pending_side_channels = Arc::clone(&pending_side_channels);
                let source_module_id = source_module_id.clone();
                let source_instance_id = source_instance_id.clone();
                let source_capabilities = source_capabilities.clone();
                let service_call_completions = Arc::clone(&service_call_completions);
                let method_resources = resources.clone();
                let function =
                    lua.create_function(move |lua, args: mlua::Variadic<LuaValue>| {
                        let offset = consume_self_arg(&args)?;
                        let supplied = args.len().saturating_sub(offset);
                        let required = signature.required;
                        if supplied < required || supplied > method.args.len() {
                            return Err(mlua::Error::runtime(format!(
                                "service method '{}.{}' expects {}..{} arguments, got {}",
                                iface,
                                method.name,
                                required,
                                method.args.len(),
                                supplied
                            )));
                        }
                        let payload = method
                            .args
                            .iter()
                            .enumerate()
                            .take(supplied)
                            .map(|(index, arg)| {
                                let lua_value = args
                                    .get(index + offset)
                                    .cloned()
                                    .expect("validated service method argument count");
                                let mut value = lua.from_value::<Value>(lua_value)?;
                                if let Some(contract) = method_contract.as_ref() {
                                    coerce_empty_tables_for_type(
                                        &mut value,
                                        &signature.args[index].type_expr,
                                        &contract.schemas.types,
                                    );
                                    if !signature.args[index]
                                        .type_expr
                                        .matches_compiled(&value, &contract.schemas.types)
                                    {
                                        return Err(mlua::Error::runtime(format!(
                                            "service method '{}.{}' argument '{}' expected {}, got {}",
                                            iface,
                                            method.name,
                                            arg.name,
                                            arg.arg_type,
                                            json_type_name(&value)
                                        )));
                                    }
                                }
                                Ok((arg.name.clone(), value))
                            })
                            .collect::<mlua::Result<serde_json::Map<String, Value>>>()?;
                        let call_id = NEXT_SERVICE_CALL_ID.fetch_add(1, Ordering::Relaxed);
                        let payload = Value::Object(payload);
                        let channel = format!("{}.{}", iface, method.name);
                        if method_contract.is_none() {
                            return Err(mlua::Error::runtime(
                                "service method has no resolved interface contract",
                            ));
                        }
                        if !signature.granted {
                            return command_result_table(
                                lua,
                                false,
                                false,
                                Some("capability denied"),
                            )
                            .map(LuaValue::Table);
                        }
                        let output_bytes =
                            envelope_json_len(&channel, &payload).map_err(mlua::Error::external)?;
                        reserve_side_effect(&method_resources, output_bytes)
                            .map_err(mlua::Error::external)?;
                        pending_side_channels.store(true, Ordering::Release);
                        events.lock().unwrap().push(PublishedEvent {
                            channel,
                            payload,
                            source_module_id: source_module_id.clone(),
                            source_capabilities: source_capabilities.clone(),
                            call_id: Some(call_id),
                            source_instance_id: Some(source_instance_id.clone()),
                        });
                        create_service_call_ticket(
                            lua,
                            call_id,
                            iface.clone(),
                            source_module_id.clone(),
                            source_instance_id.clone(),
                            source_capabilities.clone(),
                            Arc::clone(&service_call_completions),
                            Arc::clone(&events),
                            Arc::clone(&pending_side_channels),
                            method_resources.clone(),
                        )
                        .map(LuaValue::Table)
                    })?;
                // The contract is fixed for this proxy's lifetime, so later
                // lookups of the same method bypass `__index` entirely.
                proxy_table.raw_set(key.as_str(), function.clone())?;
                return Ok(LuaValue::Function(function));
            }

            // Case B: state field read from the live service payload table.
            record_tracked_field_once(&tracked_service_fields, &service_name, &key);
            service_payload_field(
                lua,
                &service_context_state,
                &service_name,
                &key,
                &absent_state,
            )
        })?,
    )?;
    meta.set(
        "__newindex",
        lua.create_function(|_, (_table, key, _value): (Table, String, LuaValue)| {
            Err::<(), _>(mlua::Error::runtime(format!(
                "service state field '{key}' is read-only"
            )))
        })?,
    )?;
    proxy.set_metatable(Some(meta))?;
    Ok(proxy)
}

/// Name of the implicit interface event that carries provider health.
const INTERFACE_HEALTH_EVENT: &str = "health";

pub(super) fn create_events_proxy(
    lua: &Lua,
    scope: &Table,
    service_name: &str,
    event_names: Vec<String>,
    subscribed_interface_events: Arc<Mutex<HashMap<String, HashMap<String, usize>>>>,
    contract: Option<Arc<InterfaceContract>>,
    source_capabilities: CapabilitySet,
) -> mlua::Result<Table> {
    let events = lua.create_table()?;
    // Every interface carries the core-published `health` event of its active
    // provider (spec 02 §5); a contract event of that name takes its place.
    let event_names = event_names
        .into_iter()
        .chain(std::iter::once(INTERFACE_HEALTH_EVENT.to_string()))
        .collect::<std::collections::BTreeSet<_>>();
    for name in event_names {
        events.set(
            name.as_str(),
            interface_event_channel(
                lua,
                scope,
                service_name,
                &name,
                Some(Arc::clone(&subscribed_interface_events)),
                contract.as_ref().map_or(true, |contract| {
                    crate::host_api::InterfaceProxy::can_subscribe_contract_event(
                        &source_capabilities,
                        contract,
                        &name,
                    )
                }),
            )?,
        )?;
    }
    Ok(events)
}

pub(super) fn existing_interface_event(
    scope: &Table,
    service: &str,
    name: &str,
) -> mlua::Result<Option<Table>> {
    let Some(registry) = scope.raw_get::<Option<Table>>("__mesh_interface_event_channels")? else {
        return Ok(None);
    };
    let Some(channels) = registry.raw_get::<Option<Table>>(service)? else {
        return Ok(None);
    };
    channels.raw_get(name)
}

// A subscriber can capture the channel or its own unsubscribe function. The
// native closure holds an mlua reference to the subscriber table, so the VM
// alone cannot collect that cycle after the owning script is gone.
pub(super) fn clear_event_channels(scope: &Table) {
    fn clear(channels: Table) {
        let keys = channels.pairs::<LuaValue, Table>()
            .flatten()
            .filter_map(|(key, channel)| {
                let subscribers = channel_subscribers(&channel).ok()?;
                let _ = subscribers.clear();
                Some(key)
            })
            .collect::<Vec<_>>();
        for key in keys {
            let _ = channels.raw_set(key, LuaValue::Nil);
        }
    }

    if let Ok(Some(module)) = scope.raw_get::<Option<Table>>("module")
        && let Ok(channels) = module.raw_get::<Table>("events")
    {
        clear(channels);
    }
    if let Ok(Some(channels)) = scope.raw_get::<Option<Table>>("__mesh_self_event_channels") {
        clear(channels);
    }
    if let Ok(Some(registry)) = scope.raw_get::<Option<Table>>("__mesh_interface_event_channels") {
        for (_, channels) in registry.pairs::<LuaValue, Table>().flatten() {
            clear(channels);
        }
    }
}

/// Resolve (or lazily create) the interface-event channel for `(service, event)`.
///
/// The channel registry lives on the per-instance `_ENV` table (`scope`), not on
/// `lua.globals()`, so that components sharing a single thread VM keep
/// independent channels and per-context subscription tracking.
pub(super) fn interface_event_channel(
    lua: &Lua,
    scope: &Table,
    service_name: &str,
    event_name: &str,
    subscribed_interface_events: Option<Arc<Mutex<HashMap<String, HashMap<String, usize>>>>>,
    subscription_allowed: bool,
) -> mlua::Result<Table> {
    let registry = match scope.raw_get::<LuaValue>("__mesh_interface_event_channels")? {
        LuaValue::Table(table) => table,
        _ => {
            let table = lua.create_table()?;
            scope.raw_set("__mesh_interface_event_channels", table.clone())?;
            table
        }
    };
    let service_table = match registry.raw_get::<LuaValue>(service_name)? {
        LuaValue::Table(table) => table,
        _ => {
            let table = lua.create_table()?;
            registry.raw_set(service_name, table.clone())?;
            table
        }
    };
    match service_table.raw_get::<LuaValue>(event_name)? {
        LuaValue::Table(channel) => Ok(channel),
        _ => {
            let channel = create_event_channel_with_policy(
                lua,
                subscribed_interface_events,
                Some((service_name.to_string(), event_name.to_string())),
                subscription_allowed,
                Some(format!(
                    "capability denied for service event '{service_name}.{event_name}'"
                )),
                false,
            )?;
            service_table.raw_set(event_name, channel.clone())?;
            Ok(channel)
        }
    }
}

const CHANNEL_SUBSCRIBERS_KEY: &str = "mesh.subscribers";

/// The subscriber set of a channel made by [`create_event_channel`].
pub(super) fn channel_subscribers(channel: &Table) -> mlua::Result<Table> {
    channel
        .metatable()
        .ok_or_else(|| mlua::Error::runtime("event channel has no subscriber set"))?
        .raw_get(CHANNEL_SUBSCRIBERS_KEY)
}

pub(super) fn create_module_event_declaration(
    lua: &Lua,
    channels: Table,
    budget: ResourceBudget,
) -> mlua::Result<Function> {
    lua.create_function(move |lua, (name, schema): (String, Table)| {
        if !crate::util::is_named_event_channel(&name) {
            return Err(mlua::Error::runtime("module.event requires a PascalCase name"));
        }
        if !channels.raw_get::<LuaValue>(name.as_str())?.is_nil() {
            return Err(mlua::Error::runtime(format!("event '{name}' is already in use")));
        }
        let mut fields = Vec::new();
        for pair in schema.pairs::<LuaValue, LuaValue>() {
            let (LuaValue::String(key), LuaValue::String(value)) = pair? else {
                return Err(mlua::Error::runtime("module.event expects field names and types"));
            };
            let key = key.to_str()?.to_owned();
            if key.is_empty() || fields.len() >= 128 {
                return Err(mlua::Error::runtime("module.event allows up to 128 named fields"));
            }
            fields.push((key, value.to_str()?.to_owned()));
        }
        let fields = crate::event_fields::EventFields::parse(&fields).map_err(mlua::Error::runtime)?;
        for field in fields.0.values() {
            if let mesh_core_service::BaseType::Named(ty) = &field.base
                && ty != mesh_core_service::contract::BUILTIN_RESULT_TYPE
            {
                return Err(mlua::Error::runtime(format!("unknown module event type '{ty}'")));
            }
        }

        let channel = create_event_channel_with_policy(lua, None, None, true, None, false)?;
        let subscribers = channel_subscribers(&channel)?;
        let event_name = name.clone();
        let budget = budget.clone();
        let emit = lua.create_function(move |lua, (_channel, payload): (Table, Table)| {
            let mut value = lua.from_value::<Value>(LuaValue::Table(payload))?;
            if let Value::Object(map) = &mut value {
                let empty_types = std::collections::BTreeMap::new();
                for (field_name, field_type) in &fields.0 {
                    if let Some(field_value) = map.get_mut(field_name) {
                        coerce_empty_tables_for_type(field_value, field_type, &empty_types);
                    }
                }
            }
            budget.validate_json(&value, "module event").map_err(mlua::Error::external)?;
            fields.validate(&event_name, &value, &HashMap::new()).map_err(mlua::Error::runtime)?;
            let snapshot = lua.to_value(&value)?;
            freeze_event(&snapshot)?;
            dispatch_event_subscribers(&subscribers, snapshot, &event_name)
        })?;
        channel.raw_set("emit", emit.clone())?;
        channel.raw_set("fire", emit)?;
        channel.set_readonly(true);
        channels.raw_set(name, channel.clone())?;
        Ok(channel)
    })
}

// Only called on a fresh conversion of bounded JSON, so there are no cycles.
fn freeze_event(value: &LuaValue) -> mlua::Result<()> {
    if let LuaValue::Table(table) = value {
        for pair in table.pairs::<LuaValue, LuaValue>() {
            freeze_event(&pair?.1)?;
        }
        table.set_readonly(true);
    }
    Ok(())
}

pub(super) fn create_event_channel(
    lua: &Lua,
    subscribed_interface_events: Option<Arc<Mutex<HashMap<String, HashMap<String, usize>>>>>,
    subscription_key: Option<(String, String)>,
) -> mlua::Result<Table> {
    create_event_channel_with_policy(
        lua,
        subscribed_interface_events,
        subscription_key,
        true,
        None,
        true,
    )
}

fn create_event_channel_with_policy(
    lua: &Lua,
    subscribed_interface_events: Option<Arc<Mutex<HashMap<String, HashMap<String, usize>>>>>,
    subscription_key: Option<(String, String)>,
    subscription_allowed: bool,
    denial_message: Option<String>,
    publisher_allowed: bool,
) -> mlua::Result<Table> {
    let channel = lua.create_table()?;
    let subscribers = lua.create_table()?;
    let next_subscription_id = Arc::new(AtomicU64::new(1));
    let event_name = subscription_key
        .as_ref()
        .map(|(service, event)| format!("{service}.{event}"))
        .unwrap_or_else(|| "unnamed".to_string());
    // Rust host delivery reaches the subscriber set through a locked
    // metatable, never a table field: a component holding another's channel
    // through bind:this must not reach callbacks other components registered.
    // The interface channel deliberately has no `emit` or `fire` member.
    let meta = lua.create_table()?;
    meta.raw_set(CHANNEL_SUBSCRIBERS_KEY, subscribers.clone())?;
    meta.raw_set("__metatable", false)?;
    channel.set_metatable(Some(meta))?;
    let subscribers_for_subscription = subscribers.clone();
    channel.set(
        "subscribe",
        lua.create_function(move |lua, (_table, callback): (Table, Function)| {
            if !subscription_allowed {
                return Err(mlua::Error::runtime(
                    denial_message
                        .clone()
                        .unwrap_or_else(|| "capability denied".to_string()),
                ));
            }
            let subscribers = subscribers_for_subscription.clone();
            let id = next_subscription_id.fetch_add(1, Ordering::Relaxed);
            subscribers.raw_set(id, callback)?;
            if let (Some(registry), Some((service_name, event_name))) =
                (&subscribed_interface_events, &subscription_key)
            {
                let mut registry = registry.lock().unwrap();
                super::observations_changed();
                *registry
                    .entry(service_name.clone())
                    .or_default()
                    .entry(event_name.clone())
                    .or_default() += 1;
            }
            let subscribed_interface_events = subscribed_interface_events.clone();
            let subscription_key = subscription_key.clone();
            Ok(lua.create_function(move |_lua, ()| {
                let existing = subscribers.raw_get::<LuaValue>(id)?;
                if !matches!(existing, LuaValue::Nil) {
                    subscribers.raw_set(id, LuaValue::Nil)?;
                    if let (Some(registry), Some((service_name, event_name))) =
                        (&subscribed_interface_events, &subscription_key)
                    {
                        let mut registry = registry.lock().unwrap();
                        if let Some(events) = registry.get_mut(service_name) {
                            if let Some(count) = events.get_mut(event_name) {
                                *count = count.saturating_sub(1);
                                if *count == 0 {
                                    events.remove(event_name);
                                    super::observations_changed();
                                }
                            }
                            if events.is_empty() {
                                registry.remove(service_name);
                            }
                        }
                    }
                }
                Ok(())
            })?)
        })?,
    )?;
    channel.set("on", channel.get::<Function>("subscribe")?)?;
    if publisher_allowed {
        let event_name_for_emit = event_name.clone();
        channel.set(
            "emit",
            lua.create_function(move |_lua, (_table, payload): (Table, LuaValue)| {
                dispatch_event_subscribers(&subscribers, payload, &event_name_for_emit)
            })?,
        )?;
        channel.set("fire", channel.get::<Function>("emit")?)?;
    }
    Ok(channel)
}

/// Dispatch a stable snapshot of subscription IDs. Looking up each callback
/// again before invocation makes an unsubscribe during an earlier callback
/// safe: removed subscribers are skipped, while newly added subscribers wait
/// for the next emission. Every callback is attempted and reported separately.
pub(super) fn dispatch_event_subscribers(
    subscribers: &Table,
    payload: LuaValue,
    event_name: &str,
) -> mlua::Result<()> {
    let mut subscription_ids = subscribers
        .pairs::<u64, Function>()
        .map(|pair| pair.map(|(id, _)| id))
        .collect::<mlua::Result<Vec<_>>>()?;
    subscription_ids.sort_unstable();

    for subscription_id in subscription_ids {
        let callback = match subscribers.raw_get::<LuaValue>(subscription_id)? {
            LuaValue::Function(callback) => callback,
            _ => continue,
        };
        if let Err(error) = callback.call::<()>(payload.clone()) {
            tracing::warn!(
                event = event_name,
                subscription_id,
                error = %error,
                "event subscriber callback failed; continuing dispatch"
            );
        }
    }
    Ok(())
}

fn create_service_state_proxy(
    lua: &Lua,
    service_name: String,
    service_context_state: Arc<Mutex<ServiceContextState>>,
    tracked_service_fields: Arc<Mutex<HashMap<String, HashSet<String>>>>,
    absent_state: Arc<serde_json::Map<String, Value>>,
    features: FeatureGate,
) -> mlua::Result<Table> {
    let state = lua.create_table()?;
    let meta = lua.create_table()?;
    meta.set(
        "__index",
        lua.create_function(move |lua, (_table, key): (Table, String)| {
            if features.unsupported(&key).is_some() {
                return Ok(LuaValue::Nil);
            }
            record_tracked_field_once(&tracked_service_fields, &service_name, &key);
            service_payload_field(
                lua,
                &service_context_state,
                &service_name,
                &key,
                &absent_state,
            )
        })?,
    )?;
    meta.set(
        "__newindex",
        lua.create_function(|_, (_table, key, _value): (Table, String, LuaValue)| {
            Err::<(), _>(mlua::Error::runtime(format!(
                "service state field '{key}' is read-only"
            )))
        })?,
    )?;
    state.set_metatable(Some(meta))?;
    Ok(state)
}

/// Proxy member returning the service's whole state, its method names and its
/// event names as one JSON document, for bridges that hand a service to
/// another language. Reading it tracks every contract state field, so an
/// effect that takes the snapshot reruns on any change.
pub(crate) const SNAPSHOT_MEMBER: &str = "__mesh_snapshot";

#[derive(serde::Serialize)]
struct ServiceSnapshot<'a> {
    events: &'a [String],
    methods: &'a [String],
    state: VisibleState<'a>,
}

struct VisibleState<'a> {
    values: &'a serde_json::Map<String, Value>,
    features: &'a FeatureGate,
}

impl serde::Serialize for VisibleState<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            self.values
                .iter()
                .filter(|(name, _)| self.features.unsupported(name).is_none()),
        )
    }
}

fn service_snapshot_function(
    lua: &Lua,
    contract: Option<&InterfaceContract>,
    features: &FeatureGate,
    service_name: &str,
    service_context_state: &Arc<Mutex<ServiceContextState>>,
    tracked_service_fields: &Arc<Mutex<HashMap<String, HashSet<String>>>>,
    absent_state: &Arc<serde_json::Map<String, Value>>,
) -> mlua::Result<mlua::Function> {
    let visible = |name: &String| features.unsupported(name).is_none();
    let fields: Vec<String> = contract
        .map(|contract| {
            contract
                .state_fields
                .iter()
                .map(|field| field.name.clone())
                .filter(visible)
                .collect()
        })
        .unwrap_or_default();
    let methods: Vec<String> = contract
        .map(|contract| contract.methods.iter().map(|m| m.name.clone()).collect())
        .unwrap_or_default();
    let events: Vec<String> = contract
        .map(|contract| contract.events.iter().map(|e| e.name.clone()).filter(visible).collect())
        .unwrap_or_default();
    let features = features.clone();
    let service_name = service_name.to_string();
    let service_context_state = Arc::clone(service_context_state);
    let tracked_service_fields = Arc::clone(tracked_service_fields);
    let absent_state = Arc::clone(absent_state);
    lua.create_function(move |_, _: mlua::Variadic<LuaValue>| {
        let payload = {
            let mut state = service_context_state.lock().unwrap();
            state.record_read(&service_name);
            state.payload(&service_name)
        };
        let empty = serde_json::Map::new();
        let completed;
        let values = match payload.as_deref() {
            Some(Value::Object(payload))
                if absent_state.keys().all(|name| payload.contains_key(name)) =>
            {
                payload
            }
            Some(Value::Object(payload)) => {
                completed = with_absent_defaults(payload, &absent_state);
                &completed
            }
            Some(_) => &empty,
            None => absent_state.as_ref(),
        };
        if fields.is_empty() {
            for field in values.keys().filter(|name| features.unsupported(name).is_none()) {
                record_tracked_field_once(&tracked_service_fields, &service_name, field);
            }
        } else {
            for field in &fields {
                record_tracked_field_once(&tracked_service_fields, &service_name, field);
            }
        }
        serde_json::to_string(&ServiceSnapshot {
            events: &events,
            methods: &methods,
            state: VisibleState { values, features: &features },
        })
        .map_err(mlua::Error::external)
    })
}

fn record_tracked_field_once(
    tracked_service_fields: &Arc<Mutex<HashMap<String, HashSet<String>>>>,
    service_name: &str,
    key: &str,
) {
    // Expression evaluation replaces the sink temporarily. Deduplicating on
    // a proxy's lifetime would hide the same field from later expressions.
    let mut tracked = tracked_service_fields.lock().unwrap();
    if let Some(fields) = tracked.get_mut(service_name) {
        if !fields.contains(key) {
            fields.insert(key.to_string());
        }
    } else {
        tracked.insert(service_name.to_string(), HashSet::from([key.to_string()]));
        super::observations_changed();
    }
}

fn service_payload_field(
    lua: &Lua,
    service_context_state: &Arc<Mutex<ServiceContextState>>,
    service_name: &str,
    key: &str,
    absent_state: &serde_json::Map<String, Value>,
) -> mlua::Result<LuaValue> {
    // Hold the lock only long enough to share the payload; the conversion
    // reads the field in place instead of deep-cloning it first.
    let payload = {
        let mut state = service_context_state.lock().unwrap();
        state.record_read(service_name);
        state.payload(service_name)
    };
    let value = match payload.as_deref() {
        Some(payload) if key == "available" && payload.get(key).is_none() => {
            Some(&PUBLISHED_AVAILABLE)
        }
        Some(payload) => payload.get(key).or_else(|| absent_state.get(key)),
        None => absent_state.get(key),
    };
    value.map_or(Ok(LuaValue::Nil), |value| lua.to_value(value))
}

/// A published payload that omits `available` comes from a present provider.
const PUBLISHED_AVAILABLE: Value = Value::Bool(true);

/// `payload` with each field it lacks taken from `absent_state`, except that
/// a missing `available` reads [`PUBLISHED_AVAILABLE`].
fn with_absent_defaults(
    payload: &serde_json::Map<String, Value>,
    absent_state: &serde_json::Map<String, Value>,
) -> serde_json::Map<String, Value> {
    let mut completed = payload.clone();
    for (name, value) in absent_state {
        if !completed.contains_key(name) {
            let value = if name == "available" { &PUBLISHED_AVAILABLE } else { value };
            completed.insert(name.clone(), value.clone());
        }
    }
    completed
}

/// What a proxy reads for every field before its service has published any
/// state, including when no provider exists, and for a field a published
/// payload lacks: `available` is false (true once a payload is published
/// without it) and each state field with a contract `default` reads that
/// default. Other fields read nil. Provider snapshots
/// arrive complete, but the shell also publishes partial payloads of its own,
/// such as a lifecycle `available` transition before the provider's first
/// snapshot.
fn absent_service_state(contract: Option<&InterfaceContract>) -> serde_json::Map<String, Value> {
    let mut state = serde_json::Map::new();
    for field in contract.map_or(&[][..], |contract| &contract.state_fields) {
        if let Some(default) = &field.default {
            state.insert(field.name.clone(), default.clone());
        }
    }
    state.insert("available".to_string(), Value::Bool(false));
    state
}

fn command_result_table(
    lua: &Lua,
    ok: bool,
    queued: bool,
    error: Option<&str>,
) -> mlua::Result<Table> {
    let result = lua.create_table()?;
    result.set("ok", ok)?;
    if ok {
        result.set("queued", queued)?;
    }
    if let Some(error) = error {
        result.set("error", error)?;
    }
    Ok(result)
}

fn service_call_snapshot(
    lua: &Lua,
    call_id: u64,
    completions: &super::SharedServiceCallCompletions,
) -> mlua::Result<Table> {
    let snapshot = lua.create_table()?;
    snapshot.set("call_id", call_id)?;
    let completion = completions.lock().unwrap().get(call_id).cloned();
    if let Some(completion) = completion {
        snapshot.set("done", true)?;
        snapshot.set("status", completion.status)?;
        snapshot.set("result", lua.to_value(&completion.result)?)?;
    } else {
        snapshot.set("done", false)?;
        snapshot.set("status", "pending")?;
    }
    Ok(snapshot)
}

fn create_service_call_ticket(
    lua: &Lua,
    call_id: u64,
    interface: String,
    source_module_id: String,
    source_instance_id: String,
    source_capabilities: CapabilitySet,
    completions: super::SharedServiceCallCompletions,
    published_events: Arc<Mutex<Vec<PublishedEvent>>>,
    pending_side_channels: Arc<AtomicBool>,
    resources: ResourceBudget,
) -> mlua::Result<Table> {
    let ticket = lua.create_table()?;
    ticket.set("call_id", call_id)?;
    ticket.set("status", "pending")?;
    ticket.set("ok", true)?;
    ticket.set("queued", true)?;

    let poll_completions = Arc::clone(&completions);
    let poll = lua.create_function(move |lua, _args: mlua::Variadic<LuaValue>| {
        service_call_snapshot(lua, call_id, &poll_completions)
    })?;
    ticket.set("poll", poll)?;
    ticket.raw_set(
        "__mesh_awaited_call",
        super::runtime::AwaitedCall::leased(call_id, &completions),
    )?;
    ticket.set(
        "await",
        super::runtime::realm_await_function(lua)?.bind(ticket.clone())?,
    )?;

    let cancel_completions = Arc::clone(&completions);
    let cancel_events = Arc::clone(&published_events);
    let cancel_pending = Arc::clone(&pending_side_channels);
    let cancel_module = source_module_id.clone();
    let cancel_instance = source_instance_id.clone();
    let cancel_capabilities = source_capabilities.clone();
    let cancel_resources = resources;
    let cancel_requested = Arc::new(AtomicBool::new(false));
    let cancel_requested_for_call = Arc::clone(&cancel_requested);
    ticket.set(
        "cancel",
        lua.create_function(move |_lua, _args: mlua::Variadic<LuaValue>| {
            if cancel_requested_for_call.swap(true, Ordering::AcqRel)
                || cancel_completions.lock().unwrap().contains(call_id)
            {
                return Ok(false);
            }
            let payload = serde_json::json!({
                "interface": interface,
                "call_id": call_id,
            });
            let output_bytes = serde_json::to_vec(&serde_json::json!({
                "channel": "mesh.service.cancel",
                "payload": &payload,
            }))
            .map_err(mlua::Error::external)?
            .len();
            reserve_side_effect(&cancel_resources, output_bytes).map_err(mlua::Error::external)?;
            cancel_pending.store(true, Ordering::Release);
            cancel_events.lock().unwrap().push(PublishedEvent {
                channel: "mesh.service.cancel".to_string(),
                payload,
                source_module_id: cancel_module.clone(),
                source_capabilities: cancel_capabilities.clone(),
                call_id: Some(call_id),
                source_instance_id: Some(cancel_instance.clone()),
            });
            Ok(true)
        })?,
    )?;

    Ok(ticket)
}

fn consume_self_arg(args: &mlua::Variadic<LuaValue>) -> mlua::Result<usize> {
    match args.get(0) {
        Some(LuaValue::Table(table)) => Ok(table
            .raw_get::<bool>("__mesh_interface_proxy")
            .map(|is_proxy| usize::from(is_proxy))?),
        _ => Ok(0),
    }
}

fn coerce_empty_tables_for_type(
    value: &mut Value,
    type_expr: &mesh_core_service::TypeExpr,
    types: &std::collections::BTreeMap<String, mesh_core_service::CompiledTypeSchema>,
) {
    if type_expr.array {
        if value.as_object().is_some_and(|map| map.is_empty()) {
            *value = Value::Array(Vec::new());
            return;
        }
        if let Value::Array(items) = value
            && let mesh_core_service::BaseType::Named(name) = &type_expr.base
            && let Some(schema) = types.get(name)
        {
            for item in items {
                if let Value::Object(map) = item {
                    for field in schema.fields.iter() {
                        if let Some(fv) = map.get_mut(&field.name) {
                            coerce_empty_tables_for_type(fv, &field.type_expr, types);
                        }
                    }
                }
            }
        }
    } else if let mesh_core_service::BaseType::Named(name) = &type_expr.base
        && let Some(schema) = types.get(name)
        && let Value::Object(map) = value
    {
        for field in schema.fields.iter() {
            if let Some(fv) = map.get_mut(&field.name) {
                coerce_empty_tables_for_type(fv, &field.type_expr, types);
            }
        }
    }
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink() -> Arc<Mutex<HashMap<String, HashSet<String>>>> {
        Arc::new(Mutex::new(HashMap::new()))
    }

    #[test]
    fn repeated_tracked_field_reads_record_once() {
        let tracked = sink();
        record_tracked_field_once(&tracked, "audio", "percent");
        record_tracked_field_once(&tracked, "audio", "percent");
        record_tracked_field_once(&tracked, "audio", "muted");

        let tracked = tracked.lock().unwrap();
        let audio = tracked.get("audio").expect("audio reads");
        assert_eq!(audio.len(), 2);
        assert!(audio.contains("percent"));
        assert!(audio.contains("muted"));
    }

    #[test]
    fn a_new_expression_scope_records_a_previously_observed_field() {
        let tracked = sink();
        record_tracked_field_once(&tracked, "audio", "percent");
        tracked.lock().unwrap().clear();
        record_tracked_field_once(&tracked, "audio", "percent");
        assert!(tracked.lock().unwrap()["audio"].contains("percent"));
    }
}

#[cfg(test)]
mod envelope_tests {
    use super::*;

    #[test]
    fn envelope_length_matches_serialized_envelope() {
        for (channel, payload) in [
            (
                "mesh.audio.set_volume",
                serde_json::json!({ "percent": 42 }),
            ),
            ("mesh.wm.focus_workspace", serde_json::json!({})),
            (
                "odd\"channel\\name",
                serde_json::json!({ "nested": { "list": [1, "two", null, 3.5] }, "u": "é\n" }),
            ),
        ] {
            let expected = serde_json::to_vec(&serde_json::json!({
                "channel": channel,
                "payload": &payload,
            }))
            .unwrap()
            .len();
            assert_eq!(envelope_json_len(channel, &payload).unwrap(), expected);
        }
    }
}

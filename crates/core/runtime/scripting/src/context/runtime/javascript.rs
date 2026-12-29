use super::ScriptContext;
use crate::context::ScriptError;
use crate::policy::ResourceBudget;
use mesh_core_component::{ScriptBlock, ScriptLang};
use mesh_core_expression::SharedCompiledExpression;
use mlua::{LuaSerdeExt, MultiValue};
use rquickjs::{CatchResultExt, Context, Ctx, Function, Runtime, function::Args};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::{
    Arc, LazyLock, Mutex,
    atomic::{AtomicBool, Ordering},
};
use swc_common::{Globals, SourceMap, errors::Handler, sync::Lrc};

/// The `mesh` API every JS or TS component sees. Service views, timers and
/// subscriptions only queue work in `__mesh_outbox`; the Luau bridge drains it
/// after each synchronous entry and performs it through the ordinary proxies
/// and task scheduler, so capabilities, contracts and budgets apply unchanged.
/// `Date.now()` and `new Date()` read [`crate::clock::wall_now`], the clock
/// Luau's `os.time` and task deadlines use, so a held test clock moves them.
const SHELL_CLOCK: &str = r#"
globalThis.Date = (function (NativeDate, now) {
    function Date(...args) {
        if (new.target === undefined) return new NativeDate(now()).toString();
        return Reflect.construct(NativeDate, args.length ? args : [now()], new.target);
    }
    Object.setPrototypeOf(Date, NativeDate);
    Date.prototype = NativeDate.prototype;
    Object.defineProperty(NativeDate.prototype, "constructor", {
        value: Date, writable: true, configurable: true,
    });
    Date.now = now;
    return Date;
})(Date, __mesh_wall_ms);
delete globalThis.__mesh_wall_ms;
"#;

fn install_shell_clock(ctx: &Ctx<'_>) -> Result<(), String> {
    let now = Function::new(ctx.clone(), || -> f64 {
        crate::clock::wall_now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as f64)
            .unwrap_or_default()
    })
    .map_err(|error| error.to_string())?;
    ctx.globals()
        .set("__mesh_wall_ms", now)
        .map_err(|error| error.to_string())?;
    ctx.eval::<(), _>(SHELL_CLOCK)
        .catch(ctx)
        .map_err(|error| error.to_string())
}

const PRELUDE: &str = r#"
const __mesh_outbox = [];
const __mesh_views = Object.create(null);
const __mesh_state = new Map();
const __mesh_handlers = new Map();
let __mesh_next = 1;
function __mesh_queue(item) {
    __mesh_outbox.push(item);
    return item.id;
}
function __mesh_set_state(view, state) {
    for (const key of __mesh_state.get(view) || []) delete view[key];
    const keys = Object.keys(state || {});
    for (const key of keys) {
        Object.defineProperty(view, key, { value: state[key], enumerable: true, configurable: true });
    }
    __mesh_state.set(view, keys);
}
function __mesh_view(name, { methods, events, state }) {
    const view = Object.create(null);
    for (const method of methods) {
        Object.defineProperty(view, method, {
            value: (...args) => __mesh_queue({ kind: "call", id: __mesh_next++, service: name, method, args, n: args.length }),
        });
    }
    Object.defineProperty(view, "on", {
        value: (event, fn) => {
            if (typeof fn !== "function") throw new TypeError("on() needs a handler function");
            if (!events.includes(event)) throw new Error(`${name} has no event ${event}`);
            const id = __mesh_next++;
            __mesh_handlers.set(id, { fn, repeat: true });
            return __mesh_queue({ kind: "on", id, service: name, event });
        },
    });
    __mesh_set_state(view, state);
    return view;
}
function __mesh_timer(ms, fn, repeat) {
    if (typeof fn !== "function") throw new TypeError("a timer needs a function");
    ms = Number(ms);
    if (!Number.isFinite(ms) || ms < 0) throw new RangeError("a timer delay must be a finite, non-negative number");
    if (repeat && ms < 16) throw new RangeError("mesh.every needs an interval of at least 16 ms");
    const id = __mesh_next++;
    __mesh_handlers.set(id, { fn, repeat });
    return __mesh_queue({ kind: "timer", id, ms, every: repeat });
}
let __mesh_props = Object.freeze(Object.create(null));
function __mesh_freeze(value) {
    if (value !== null && typeof value === "object") {
        for (const key of Object.keys(value)) __mesh_freeze(value[key]);
        Object.freeze(value);
    }
    return value;
}
function __mesh_set_props(props) {
    if (props != null) __mesh_props = __mesh_freeze(Object.setPrototypeOf(props, null));
}
const mesh = Object.freeze({
    get props() { return __mesh_props; },
    use(spec) {
        const view = __mesh_views[String(spec).split("@")[0]];
        if (!view) throw new Error(`${spec} is not imported: pass mesh.use a string literal`);
        return view;
    },
    after(ms, fn) { return __mesh_timer(ms, fn, false); },
    every(ms, fn) { return __mesh_timer(ms, fn, true); },
    cancel(id) {
        if (__mesh_handlers.delete(id)) __mesh_queue({ kind: "cancel", id });
    },
});
function __mesh_boot(snapshots, props) {
    __mesh_set_props(props);
    for (const name in snapshots) __mesh_views[name] = __mesh_view(name, snapshots[name]);
}
function __mesh_update(snapshots, props) {
    __mesh_set_props(props);
    for (const name in snapshots) {
        if (__mesh_views[name]) __mesh_set_state(__mesh_views[name], snapshots[name].state);
    }
    if (typeof onUpdate === "function") return onUpdate();
}
function __mesh_fire(id, payload) {
    const handler = __mesh_handlers.get(id);
    if (!handler) return;
    if (!handler.repeat) __mesh_handlers.delete(id);
    return handler.fn(payload);
}
function __mesh_result(id, result) {
    if (typeof onResult === "function") return onResult(id, result);
}
function __mesh_dispatch(...args) { return dispatch(...args); }
function __mesh_model() { return model; }
function __mesh_take() {
    if (__mesh_outbox.length !== 0) return __mesh_outbox.splice(0);
}
"#;

/// The JS entry points the bridge may call; each runs synchronously and
/// publishes the model and the queued work it left behind.
const ENTRIES: [&str; 4] = ["dispatch", "__mesh_update", "__mesh_fire", "__mesh_result"];

/// Performs a JS component's queued work through the ordinary Luau proxies
/// and task scheduler. `%SERVICES%` becomes one `require` per imported spec.
const BRIDGE: &str = r#"
local js = __mesh_js
__mesh_js = nil
local services = {}
%SERVICES%
local function snapshots()
    local out = {}
    for name, proxy in pairs(services) do
        out[name] = proxy.__mesh_snapshot()
    end
    return out
end
local handles = {}
local unsubscribe = {}
local deliver
local published
local function invoke(entry, ...)
    deliver(js.call(entry, published, ...))
end
local function settle(item, ticket)
    if type(ticket) == "table" and ticket.queued and type(ticket.await) == "function" then
        task.spawn(function()
            invoke("__mesh_result", item.id, ticket:await())
        end)
    else
        invoke("__mesh_result", item.id, ticket)
    end
end
local function perform(item)
    local kind = item.kind
    if kind == "call" then
        local proxy = services[item.service]
        local method = proxy and proxy[item.method]
        if type(method) ~= "function" then
            error(tostring(item.service) .. " has no method " .. tostring(item.method))
        end
        local ticket = method(table.unpack(item.args or {}, 1, item.n or 0))
        if js.wants_results() then settle(item, ticket) end
    elseif kind == "timer" then
        local function fire()
            if handles[item.id] == nil then return end
            if not item.every then handles[item.id] = nil end
            invoke("__mesh_fire", item.id)
            if item.every and handles[item.id] ~= nil then
                handles[item.id] = task.delay(item.ms, fire)
            end
        end
        handles[item.id] = task.delay(item.ms, fire)
    elseif kind == "on" then
        local channel = services[item.service][item.event]
        unsubscribe[item.id] = channel:on(function(payload)
            invoke("__mesh_fire", item.id, payload)
        end)
    elseif kind == "cancel" then
        local handle = handles[item.id]
        handles[item.id] = nil
        if handle ~= nil then task.cancel(handle) end
        local off = unsubscribe[item.id]
        unsubscribe[item.id] = nil
        if off ~= nil then off() end
    end
end
deliver = function(next_model, outbox)
    published = next_model
    model = next_model
    if outbox ~= nil then
        for _, item in ipairs(outbox) do perform(item) end
    end
end
local last_props = props
deliver(js.init(snapshots(), last_props))
js.init = nil
local has_services = next(services) ~= nil
if has_services or js.has_props or (last_props and next(last_props) ~= nil) then
    effect(function()
        local changed = props ~= last_props
        if has_services or changed then
            invoke("__mesh_update", snapshots(), changed and props or nil)
            last_props = props
        end
    end)
end
function dispatch(...)
    invoke("dispatch", ...)
end
local ready = false
function init(self)
    if js.persistent() then
        local saved = self.storage.js_state
        if saved ~= nil then deliver(js.restore(saved)) end
    end
    ready = true
end
function unmount(self)
    if not ready or not js.persistent() then return end
    local saved = js.save()
    if self.storage.js_state ~= saved then self.storage.js_state = saved end
end
"#;

fn strip_types(source: &str) -> Result<String, ScriptError> {
    let source_map = Lrc::new(SourceMap::default());
    let handler = Handler::with_emitter_writer(Box::new(std::io::sink()), Some(source_map.clone()));
    let options = swc_ts_fast_strip::Options {
        module: Some(false),
        ..Default::default()
    };
    swc_common::GLOBALS.set(&Globals::new(), || {
        swc_ts_fast_strip::operate(&source_map, &handler, source.to_owned(), options)
            .map(|result| result.code)
            .map_err(|error| ScriptError::InitFailed(error.to_string()))
    })
}

/// Literal imports of the host's `mesh.use`, in source order. QuickJS reports
/// syntax errors when evaluating the original script.
fn service_specs(source: &str) -> Vec<String> {
    use swc_common::{Mark, SyntaxContext};
    use swc_ecma_ast::{CallExpr, Callee, Expr, Lit, MemberProp};
    use swc_ecma_visit::{Visit, VisitMutWith, VisitWith};

    struct Imports {
        global: SyntaxContext,
        specs: Vec<String>,
    }

    impl Visit for Imports {
        fn visit_call_expr(&mut self, call: &CallExpr) {
            if let Callee::Expr(callee) = &call.callee
                && let Expr::Member(member) = &**callee
                && let Expr::Ident(owner) = &*member.obj
                && owner.sym == "mesh"
                && owner.ctxt == self.global
                && matches!(&member.prop, MemberProp::Ident(name) if name.sym == "use")
                && let Some(arg) = call.args.first()
                && arg.spread.is_none()
            {
                let literal = match &*arg.expr {
                    Expr::Lit(Lit::Str(value)) => Some(&value.value),
                    Expr::Tpl(template) if template.exprs.is_empty() => template
                        .quasis
                        .first()
                        .and_then(|part| part.cooked.as_ref()),
                    _ => None,
                };
                if let Some(spec) = literal.and_then(|atom| atom.as_str())
                    && spec.starts_with("mesh.")
                    && !spec.chars().any(char::is_control)
                    && !self.specs.iter().any(|known| known == spec)
                {
                    self.specs.push(spec.to_owned());
                }
            }
            call.visit_children_with(self);
        }
    }

    swc_common::GLOBALS.set(&Globals::new(), || {
        let map = SourceMap::default();
        let file = map.new_source_file(swc_common::FileName::Anon.into(), source.to_owned());
        let Ok(mut script) = swc_ecma_parser::parse_file_as_script(
            &file,
            Default::default(),
            swc_ecma_ast::EsVersion::latest(),
            None,
            &mut Vec::new(),
        ) else {
            return Vec::new();
        };
        let global = Mark::new();
        script.visit_mut_with(&mut swc_ecma_transforms_base::resolver(
            global,
            Mark::new(),
            false,
        ));
        let mut imports = Imports {
            global: SyntaxContext::empty().apply_mark(global),
            specs: Vec::new(),
        };
        script.visit_with(&mut imports);
        imports.specs
    })
}

fn bridge_source(specs: &[String]) -> String {
    let services = specs
        .iter()
        .map(|spec| {
            let name = spec.split('@').next().unwrap_or(spec);
            format!("services[{name:?}] = require({spec:?})")
        })
        .collect::<Vec<_>>()
        .join("\n");
    BRIDGE.replace("%SERVICES%", &services)
}

struct PreparedScript {
    lang: ScriptLang,
    source: Arc<str>,
    code: Arc<str>,
    bridge: Arc<str>,
}

impl PreparedScript {
    fn prepare(lang: ScriptLang, source: &str) -> Result<Arc<Self>, ScriptError> {
        // Only source-derived text is shared. Each mount resolves the bridge's
        // imports against its own grants and runs in a fresh QuickJS context.
        static CACHE: Mutex<VecDeque<Arc<PreparedScript>>> = Mutex::new(VecDeque::new());
        static NO_IMPORTS: LazyLock<Arc<str>> = LazyLock::new(|| bridge_source(&[]).into());
        const ENTRY_LIMIT: usize = 32;
        const BYTE_LIMIT: usize = 32 * 1024;
        if source.len() <= BYTE_LIMIT {
            let mut cache = CACHE.lock().unwrap();
            if let Some(index) = cache
                .iter()
                .position(|item| item.lang == lang && item.source.as_ref() == source)
            {
                let found = cache.remove(index).unwrap();
                cache.push_front(Arc::clone(&found));
                return Ok(found);
            }
        }

        let source: Arc<str> = Arc::from(source);
        let code: Arc<str> = if lang == ScriptLang::TypeScript {
            strip_types(&source)?.into()
        } else {
            Arc::clone(&source)
        };
        let specs = service_specs(&code);
        let bridge = if specs.is_empty() {
            Arc::clone(&NO_IMPORTS)
        } else {
            bridge_source(&specs).into()
        };
        let size = source.len() + code.len() + bridge.len();
        let prepared = Arc::new(Self {
            lang,
            source,
            code,
            bridge,
        });
        if size <= BYTE_LIMIT {
            let mut cache = CACHE.lock().unwrap();
            if cache.len() >= ENTRY_LIMIT {
                cache.pop_back();
            }
            cache.push_front(Arc::clone(&prepared));
        }
        Ok(prepared)
    }
}

fn encode_snapshot<'js>(
    ctx: &Ctx<'js>,
    value: rquickjs::Value<'js>,
    budget: &ResourceBudget,
    label: &str,
) -> Result<rquickjs::CString<'js>, String> {
    let encoded = ctx
        .json_stringify(value)
        .catch(ctx)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("{label} must contain a JSON value"))?
        .to_cstring()
        .map_err(|error| error.to_string())?;
    budget
        .reserve_output(encoded.len())
        .map_err(|error| error.to_string())?;
    Ok(encoded)
}

fn decode_snapshot(encoded: &str, budget: &ResourceBudget, label: &str) -> Result<Value, String> {
    let value = serde_json::from_str(encoded).map_err(|error| error.to_string())?;
    budget
        .validate_json(&value, label)
        .map_err(|error| error.to_string())?;
    Ok(value)
}

fn json_snapshot<'js>(
    ctx: &Ctx<'js>,
    value: rquickjs::Value<'js>,
    budget: &ResourceBudget,
    label: &str,
) -> Result<Value, String> {
    let encoded = encode_snapshot(ctx, value, budget, label)?;
    decode_snapshot(encoded.as_str(), budget, label)
}

#[derive(Default)]
enum LastModel {
    #[default]
    Empty,
    Candidate(u64),
    Repeated {
        encoded: Box<str>,
        fingerprint: u64,
    },
}

#[derive(Clone, Debug, Default)]
pub(super) struct PendingModel(Arc<Mutex<Option<(u64, Value)>>>);

impl PendingModel {
    pub(super) fn take(&self) -> Option<(u64, Value)> {
        self.0.lock().unwrap().take()
    }
}

// Luau uses doubles and converts integral values back to integers. Leave
// ambiguous numbers and serde's reserved object keys to the normal decoder.
fn round_trips_through_luau(value: &Value) -> bool {
    match value {
        Value::Number(number) => {
            number
                .as_i64()
                .is_some_and(|n| n.unsigned_abs() < (1 << 53))
                || number.as_f64().is_some_and(|n| n.fract() != 0.0)
        }
        Value::Array(values) => values.iter().all(round_trips_through_luau),
        Value::Object(fields) => fields.iter().all(|(key, value)| {
            !key.starts_with("$serde_json::") && round_trips_through_luau(value)
        }),
        _ => true,
    }
}

#[derive(Default)]
struct ModelBridge {
    last: LastModel,
    pending: PendingModel,
}

impl ModelBridge {
    fn publish(
        &mut self,
        lua: &mlua::Lua,
        previous: mlua::Value,
        encoded: &str,
        budget: &ResourceBudget,
    ) -> Result<mlua::Value, String> {
        // Luau expressions may have edited a nested table since publication.
        if let LastModel::Repeated {
            encoded: cached,
            fingerprint,
        } = &self.last
            && cached.as_ref() == encoded
            && super::lua_value_fingerprint(lua, &previous) == Some(*fingerprint)
        {
            return Ok(previous);
        }
        let model = decode_snapshot(encoded, budget, "component model")?;
        let value = lua.to_value(&model).map_err(|error| error.to_string())?;
        let fingerprint = (value.is_table() && (1024..=64 * 1024).contains(&encoded.len()))
            .then(|| super::lua_value_fingerprint(lua, &value))
            .flatten();
        self.last = if let Some(fingerprint) = fingerprint {
            if round_trips_through_luau(&model) {
                *self.pending.0.lock().unwrap() = Some((fingerprint, model));
            }
            // A hash only decides whether to store the bytes. A hit always
            // requires an exact match, and changing models keep no copy.
            use std::hash::Hasher;
            let mut hasher = ahash::AHasher::default();
            hasher.write(encoded.as_bytes());
            let hash = hasher.finish();
            if matches!(&self.last, LastModel::Candidate(last) if *last == hash) {
                LastModel::Repeated {
                    encoded: encoded.into(),
                    fingerprint,
                }
            } else {
                LastModel::Candidate(hash)
            }
        } else {
            LastModel::Empty
        };
        Ok(value)
    }
}

// A global lexical binding (let or const) is invisible to globals().get.
// The prelude accessors resolve the current binding without recompiling it.
fn read_component<'js>(ctx: &Ctx<'js>, name: &str) -> Result<rquickjs::Value<'js>, String> {
    ctx.globals()
        .get::<_, Function>(name)
        .and_then(|read| read.call(()))
        .catch(ctx)
        .map_err(|error| error.to_string())
}

/// The model and the drained outbox, the pair every entry hands back to Luau.
fn publish(
    lua: &mlua::Lua,
    ctx: &Ctx<'_>,
    budget: &ResourceBudget,
    previous: Option<(&mut ModelBridge, mlua::Value)>,
) -> Result<MultiValue, String> {
    let encoded = encode_snapshot(
        ctx,
        read_component(ctx, "__mesh_model")?,
        budget,
        "component model",
    )?;
    let model = match previous {
        Some((cache, previous)) => cache.publish(lua, previous, encoded.as_str(), budget)?,
        None => {
            let model = decode_snapshot(encoded.as_str(), budget, "component model")?;
            lua.to_value(&model).map_err(|error| error.to_string())?
        }
    };
    drop(encoded);
    let outbox = read_component(ctx, "__mesh_take")?;
    let outbox = if outbox.is_undefined() {
        // Charge the same output budget as the serialized empty request list.
        budget
            .reserve_output(2)
            .map_err(|error| error.to_string())?;
        mlua::Value::Nil
    } else {
        let requests = json_snapshot(ctx, outbox, budget, "component requests")?;
        lua.to_value(&requests).map_err(|error| error.to_string())?
    };
    Ok(MultiValue::from_vec(vec![model, outbox]))
}

fn call_js(
    ctx: &Ctx<'_>,
    function: &str,
    args: Vec<Value>,
    budget: &ResourceBudget,
) -> Result<(), String> {
    let function: Function = match function {
        "restoreState" => ctx.eval(function),
        "dispatch" => ctx.globals().get("__mesh_dispatch"),
        _ => ctx.globals().get(function),
    }
    .catch(ctx)
    .map_err(|error| error.to_string())?;
    let mut values = Args::new(ctx.clone(), args.len());
    for arg in args {
        budget
            .validate_json(&arg, "component action")
            .map_err(|error| error.to_string())?;
        match arg {
            Value::Null => values.push_arg(rquickjs::Null),
            Value::Bool(value) => values.push_arg(value),
            Value::String(value) => values.push_arg(value),
            _ => ctx
                .json_parse(arg.to_string())
                .and_then(|value| values.push_arg(value)),
        }
        .map_err(|error| error.to_string())?;
    }
    let result = function
        .call_arg::<rquickjs::Value>(values)
        .catch(ctx)
        .map_err(|error| error.to_string())?;
    if result.is_promise() {
        return Err("component callbacks must return synchronously".to_owned());
    }
    Ok(())
}

/// Lua arguments as JSON. Functions and other host values inside them, such
/// as a service ticket's `await`, are dropped rather than rejected.
fn lua_json(lua: &mlua::Lua, value: mlua::Value) -> mlua::Result<Value> {
    lua.from_value_with(
        value,
        mlua::DeserializeOptions::new().deny_unsupported_types(false),
    )
}

// Host publication replaces the props table. A service-only update leaves
// the previous QuickJS snapshot intact and sends no prop payload.
fn component_inputs(lua: &mlua::Lua, mut args: MultiValue) -> mlua::Result<Vec<Value>> {
    let Some(mlua::Value::Table(snapshots)) = args.pop_front() else {
        return Err(mlua::Error::runtime("missing service snapshots"));
    };
    let mut views = serde_json::Map::new();
    for pair in snapshots.pairs::<String, String>() {
        let (name, snapshot) = pair?;
        views.insert(
            name,
            serde_json::from_str(&snapshot).map_err(mlua::Error::external)?,
        );
    }
    let mut inputs = vec![Value::Object(views)];
    if let Some(props @ mlua::Value::Table(_)) = args.pop_front() {
        inputs.push(lua_json(lua, props)?);
    }
    Ok(inputs)
}

impl ScriptContext {
    /// Runs a JS or erasable TS component in its own bounded QuickJS context.
    /// Templates read its JSON model and dispatch synchronous actions; the
    /// `mesh` API reaches services, events and timers through a Luau bridge.
    pub fn execute_javascript_component(
        &mut self,
        script: &ScriptBlock,
        expressions: &[SharedCompiledExpression],
    ) -> Result<(), ScriptError> {
        let prepared = PreparedScript::prepare(script.lang, &script.source)?;
        self.ensure_initialized()?;
        let budget = self.budget.clone();
        let realm_budget = self.realm_policy.budget();
        let runtime = Runtime::new().map_err(|error| ScriptError::InitFailed(error.to_string()))?;
        runtime.set_memory_limit(budget.config().memory_limit as usize);
        runtime.set_max_stack_size(512 * 1024);
        let interrupts = budget.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || interrupts.checkpoint(1).is_err())));
        let context =
            Context::full(&runtime).map_err(|error| ScriptError::InitFailed(error.to_string()))?;
        context
            .with(|ctx| {
                install_shell_clock(&ctx)?;
                ctx.eval::<(), _>(PRELUDE)
                    .catch(&ctx)
                    .map_err(|error| error.to_string())
            })
            .map_err(ScriptError::InitFailed)?;
        let persistent = Arc::new(AtomicBool::new(false));
        let pending = PendingModel::default();
        let api = self.javascript_api(
            pending.clone(),
            context,
            budget,
            realm_budget,
            Arc::clone(&prepared.code),
            Arc::clone(&persistent),
        )?;
        self.env()
            .raw_set("__mesh_js", api)
            .map_err(|error| ScriptError::InitFailed(error.to_string()))?;
        self.compile_and_execute_component_with_compiled(&prepared.bridge, &[], expressions)?;
        self.pending_js_model = Some(pending);
        Ok(())
    }

    fn javascript_api(
        &self,
        pending: PendingModel,
        context: Context,
        budget: ResourceBudget,
        realm_budget: ResourceBudget,
        source: Arc<str>,
        persistent: Arc<AtomicBool>,
    ) -> Result<mlua::Table, ScriptError> {
        let lua = self.lua();
        let err = |error: mlua::Error| ScriptError::InitFailed(error.to_string());
        let api = lua.create_table().map_err(err)?;

        let (ctx_init, budget_init, realm_init, persistent_init) = (
            context.clone(),
            budget.clone(),
            realm_budget.clone(),
            Arc::clone(&persistent),
        );
        let has_props = self
            .prop_layers
            .lock()
            .unwrap()
            .as_object()
            .is_some_and(|layers| !layers.is_empty());
        api.raw_set("has_props", has_props).map_err(err)?;
        let init = lua
            .create_function(move |lua, args: MultiValue| {
                let guard = budget_init.begin_context_callback(&realm_init, lua);
                let inputs = component_inputs(lua, args)?;
                let value = ctx_init
                    .with(|ctx| {
                        call_js(&ctx, "__mesh_boot", inputs, &budget_init)?;
                        ctx.eval::<(), _>(source.as_bytes())
                            .catch(&ctx)
                            .map_err(|error| error.to_string())?;
                        let hooks: bool = ctx
                            .eval("typeof saveState === 'function' && typeof restoreState === 'function'")
                            .catch(&ctx)
                            .map_err(|error| error.to_string())?;
                        persistent_init.store(hooks, Ordering::Relaxed);
                        publish(lua, &ctx, &budget_init, None)
                    })
                    .map_err(mlua::Error::runtime)?;
                guard.finish().map_err(mlua::Error::external)?;
                Ok(value)
            })
            .map_err(err)?;
        api.raw_set("init", init).map_err(err)?;

        let (ctx_call, budget_call, realm_call) =
            (context.clone(), budget.clone(), realm_budget.clone());
        let mut bridge = ModelBridge {
            last: LastModel::Empty,
            pending,
        };
        let call = lua
            .create_function_mut(
                move |lua, (entry, previous, args): (String, mlua::Value, MultiValue)| {
                    if !ENTRIES.contains(&entry.as_str()) {
                        return Err(mlua::Error::runtime(format!(
                            "unknown component entry {entry}"
                        )));
                    }
                    let guard = budget_call.begin_context_callback(&realm_call, lua);
                    let args = if entry == "__mesh_update" {
                        component_inputs(lua, args)?
                    } else {
                        args.into_iter()
                            .map(|arg| lua_json(lua, arg))
                            .collect::<mlua::Result<Vec<Value>>>()?
                    };
                    let value = ctx_call
                        .with(|ctx| {
                            call_js(&ctx, &entry, args, &budget_call)?;
                            publish(lua, &ctx, &budget_call, Some((&mut bridge, previous)))
                        })
                        .map_err(mlua::Error::runtime)?;
                    guard.finish().map_err(mlua::Error::external)?;
                    Ok(value)
                },
            )
            .map_err(err)?;
        api.raw_set("call", call).map_err(err)?;

        let ctx_wants = context.clone();
        let wants_results = lua
            .create_function(move |_, ()| {
                ctx_wants
                    .with(|ctx| ctx.eval::<bool, _>("typeof onResult === 'function'"))
                    .map_err(|error| mlua::Error::runtime(error.to_string()))
            })
            .map_err(err)?;
        api.raw_set("wants_results", wants_results).map_err(err)?;

        let persistent_flag = Arc::clone(&persistent);
        let is_persistent = lua
            .create_function(move |_, ()| Ok(persistent_flag.load(Ordering::Relaxed)))
            .map_err(err)?;
        api.raw_set("persistent", is_persistent).map_err(err)?;

        let (ctx_restore, budget_restore, realm_restore) =
            (context.clone(), budget.clone(), realm_budget.clone());
        let restore = lua
            .create_function(move |lua, saved: String| {
                let guard = budget_restore.begin_context_callback(&realm_restore, lua);
                let decoded: Value = serde_json::from_str(&saved).map_err(mlua::Error::external)?;
                let value = ctx_restore
                    .with(|ctx| {
                        call_js(&ctx, "restoreState", vec![decoded], &budget_restore).map_err(
                            |error| error.replace("component callbacks", "restoreState"),
                        )?;
                        publish(lua, &ctx, &budget_restore, None)
                    })
                    .map_err(mlua::Error::runtime)?;
                guard.finish().map_err(mlua::Error::external)?;
                Ok(value)
            })
            .map_err(err)?;
        api.raw_set("restore", restore).map_err(err)?;

        let (ctx_save, budget_save, realm_save) = (context, budget, realm_budget);
        let save = lua
            .create_function(move |lua, ()| {
                let guard = budget_save.begin_context_callback(&realm_save, lua);
                let value = ctx_save
                    .with(|ctx| -> Result<mlua::Value, String> {
                        let save: Function = ctx
                            .eval("saveState")
                            .catch(&ctx)
                            .map_err(|error| error.to_string())?;
                        let value = save
                            .call::<_, rquickjs::Value>(())
                            .catch(&ctx)
                            .map_err(|error| error.to_string())?;
                        if value.is_promise() {
                            return Err("saveState must return synchronously".into());
                        }
                        let snapshot =
                            json_snapshot(&ctx, value, &budget_save, "saved component state")?;
                        lua.create_string(snapshot.to_string())
                            .map(mlua::Value::String)
                            .map_err(|error| error.to_string())
                    })
                    .map_err(mlua::Error::runtime)?;
                guard.finish().map_err(mlua::Error::external)?;
                Ok(value)
            })
            .map_err(err)?;
        api.raw_set("save", save).map_err(err)?;
        Ok(api)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_values_only_move_into_matching_luau_state() {
        use mesh_core_elements::VariableStore;
        let mut ctx = ScriptContext::new("@test/js-sync", Default::default()).unwrap();
        ctx.load_script("model = {}").unwrap();
        let budget = ctx.budget.clone();
        let mut bridge = ModelBridge::default();
        ctx.pending_js_model = Some(bridge.pending.clone());
        for edited in [false, true] {
            let encoded = serde_json::json!({
                "padding": "x".repeat(1024),
                "row": {"id": 42, "active": true, "value": 0.125},
                "empty": [], "object": {}, "null": null
            })
            .to_string();
            let value = bridge
                .publish(ctx.lua(), mlua::Value::Nil, &encoded, &budget)
                .unwrap();
            assert!(bridge.pending.0.lock().unwrap().is_some());
            if edited {
                let row: mlua::Table = value.as_table().unwrap().get("row").unwrap();
                row.set("id", 7).unwrap();
            }
            let expected = ctx.lua().from_value::<Value>(value.clone()).unwrap();
            ctx.env().raw_set("model", value).unwrap();
            ctx.sync_state_from_lua();
            assert_eq!(ctx.state.get_ref("model"), Some(&expected));
            assert!(bridge.pending.take().is_none());
        }
        for number in [
            serde_json::json!(9007199254740993_u64),
            serde_json::json!(2.0),
        ] {
            assert!(!round_trips_through_luau(&number));
        }
    }

    #[test]
    fn repeated_models_recheck_nested_luau_writes_and_release_large_buffers() {
        let lua = mlua::Lua::new();
        let budget = crate::policy::RuntimePolicy::default().budget();
        let mut last = ModelBridge::default();
        let encoded = serde_json::json!({"pad": "a".repeat(1024), "row": {"x": 1}}).to_string();
        let mut value = mlua::Value::Nil;
        for _ in 0..2 {
            value = last.publish(&lua, value, &encoded, &budget).unwrap();
        }
        let same = last
            .publish(&lua, value.clone(), &encoded, &budget)
            .unwrap();
        assert_eq!(same.to_pointer(), value.to_pointer());
        let row: mlua::Table = same.as_table().unwrap().get("row").unwrap();
        row.set("x", 2).unwrap();
        let restored = last.publish(&lua, same, &encoded, &budget).unwrap();
        assert_ne!(restored.to_pointer(), value.to_pointer());
        assert_eq!(lua.from_value::<Value>(restored).unwrap()["row"]["x"], 1);
        last.publish(&lua, value, "{}", &budget).unwrap();
        assert!(matches!(last.last, LastModel::Empty));
    }

    #[test]
    fn prepared_scripts_follow_edits_language_and_size_limits() {
        let source = r#"const count: number = 5; let model = count;"#;
        let typed = PreparedScript::prepare(ScriptLang::TypeScript, source).unwrap();
        let plain = PreparedScript::prepare(ScriptLang::JavaScript, source).unwrap();
        assert_eq!(&*plain.code, source);
        assert!(!typed.code.contains(": number"));
        let edited = PreparedScript::prepare(
            ScriptLang::TypeScript,
            r#"let model = mesh.use("mesh.audio").percent;"#,
        )
        .unwrap();
        assert!(edited.bridge.contains("mesh.audio"));
        assert!(!typed.bridge.contains("mesh.audio"));

        let large = format!("// {}\nlet model = 4;", "x".repeat(33 * 1024));
        let first = PreparedScript::prepare(ScriptLang::JavaScript, &large).unwrap();
        let second = PreparedScript::prepare(ScriptLang::JavaScript, &large).unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(first.code, second.code);
    }

    #[test]
    fn only_string_literal_mesh_specs_are_imported_once() {
        let specs = service_specs(
            r#"const a = mesh.use("mesh.audio@>=1.0");
               const b = mesh.use( 'mesh.media' );
               const c = mesh.use(`mesh.audio@>=1.0`);
               const d = mesh.use(name);
               const e = mesh.use(`mesh.${x}`);
               const f = mesh.use("other.thing");
               const example = /mesh.use("mesh.regex")/;
               other.mesh.use("mesh.nested");
               function shadow(mesh) { mesh.use("mesh.local"); }
               mesh /* global */ . use ("mesh.\u006dedia");
               // mesh.use("mesh.comment")
               "#,
        );
        assert_eq!(specs, ["mesh.audio@>=1.0", "mesh.media"]);
        let bridge = bridge_source(&specs);
        assert!(bridge.contains(r#"services["mesh.audio"] = require("mesh.audio@>=1.0")"#));
        assert!(bridge.contains(r#"services["mesh.media"] = require("mesh.media")"#));
    }
}

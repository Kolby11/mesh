use super::ScriptContext;
use crate::context::ScriptError;
use crate::policy::ResourceBudget;
use mesh_core_component::{ScriptBlock, ScriptLang};
use mesh_core_expression::SharedCompiledExpression;
use mlua::{LuaSerdeExt, MultiValue};
use rquickjs::{CatchResultExt, Context, Ctx, Function, Runtime, function::Args};
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use swc_common::{Globals, SourceMap, errors::Handler, sync::Lrc};

/// The `mesh` API every JS or TS component sees. Service views, timers and
/// subscriptions only queue work in `__mesh_outbox`; the Luau bridge drains it
/// after each synchronous entry and performs it through the ordinary proxies
/// and task scheduler, so capabilities, contracts and budgets apply unchanged.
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
function __mesh_view(name, snapshot) {
    const view = Object.create(null);
    for (const method of snapshot.methods) {
        Object.defineProperty(view, method, {
            value: (...args) => __mesh_queue({ kind: "call", id: __mesh_next++, service: name, method, args, n: args.length }),
        });
    }
    Object.defineProperty(view, "on", {
        value: (event, fn) => {
            if (typeof fn !== "function") throw new TypeError("on() needs a handler function");
            if (!snapshot.events.includes(event)) throw new Error(`${name} has no event ${event}`);
            const id = __mesh_next++;
            __mesh_handlers.set(id, { fn, repeat: true });
            return __mesh_queue({ kind: "on", id, service: name, event });
        },
    });
    __mesh_set_state(view, snapshot.state);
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
const mesh = Object.freeze({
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
function __mesh_boot(snapshots) {
    for (const name in snapshots) __mesh_views[name] = __mesh_view(name, snapshots[name]);
}
function __mesh_update(snapshots) {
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
function __mesh_take() {
    return __mesh_outbox.splice(0);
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
local function settle(item, ticket)
    if type(ticket) == "table" and ticket.queued and type(ticket.await) == "function" then
        task.spawn(function()
            deliver(js.call("__mesh_result", item.id, ticket:await()))
        end)
    else
        deliver(js.call("__mesh_result", item.id, ticket))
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
            deliver(js.call("__mesh_fire", item.id))
            if item.every and handles[item.id] ~= nil then
                handles[item.id] = task.delay(item.ms, fire)
            end
        end
        handles[item.id] = task.delay(item.ms, fire)
    elseif kind == "on" then
        local channel = services[item.service][item.event]
        unsubscribe[item.id] = channel:on(function(payload)
            deliver(js.call("__mesh_fire", item.id, payload))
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
    model = next_model
    if outbox ~= nil then
        for _, item in ipairs(outbox) do perform(item) end
    end
end
deliver(js.init(snapshots()))
if next(services) ~= nil then
    effect(function()
        deliver(js.call("__mesh_update", snapshots()))
    end)
end
function dispatch(...)
    deliver(js.call("dispatch", ...))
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

/// The string-literal specs passed to `mesh.use`, in first-use order. Only
/// literals are imported, as with Luau's static `require`.
fn service_specs(source: &str) -> Vec<String> {
    let mut specs: Vec<String> = Vec::new();
    let mut rest = source;
    while let Some(at) = rest.find("mesh.use(") {
        rest = &rest[at + "mesh.use(".len()..];
        let trimmed = rest.trim_start();
        let Some(quote) = trimmed.chars().next().filter(|c| matches!(c, '"' | '\'' | '`')) else {
            continue;
        };
        let body = &trimmed[1..];
        let Some(end) = body.find(quote) else {
            continue;
        };
        let spec = &body[..end];
        if spec.starts_with("mesh.")
            && !spec.contains(['\\', '$', '\n'])
            && !specs.iter().any(|known| known == spec)
        {
            specs.push(spec.to_owned());
        }
    }
    specs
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

fn json_snapshot<'js>(
    ctx: &Ctx<'js>,
    value: rquickjs::Value<'js>,
    budget: &ResourceBudget,
    label: &str,
) -> Result<Value, String> {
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
    let value = serde_json::from_str(encoded.as_str()).map_err(|error| error.to_string())?;
    budget
        .validate_json(&value, label)
        .map_err(|error| error.to_string())?;
    Ok(value)
}

fn eval_global<'js>(ctx: &Ctx<'js>, name: &str) -> Result<rquickjs::Value<'js>, String> {
    ctx.eval::<rquickjs::Value, _>(name)
        .catch(ctx)
        .map_err(|error| error.to_string())
}

/// The model and the drained outbox, the pair every entry hands back to Luau.
fn publish(
    lua: &mlua::Lua,
    ctx: &Ctx<'_>,
    budget: &ResourceBudget,
) -> Result<MultiValue, String> {
    let model = json_snapshot(ctx, eval_global(ctx, "model")?, budget, "component model")?;
    let outbox = eval_global(ctx, "__mesh_take()")?;
    let outbox = json_snapshot(ctx, outbox, budget, "component requests")?;
    let outbox = match outbox {
        Value::Array(items) if items.is_empty() => mlua::Value::Nil,
        outbox => lua.to_value(&outbox).map_err(|error| error.to_string())?,
    };
    Ok(MultiValue::from_vec(vec![
        lua.to_value(&model).map_err(|error| error.to_string())?,
        outbox,
    ]))
}

fn call_js(
    ctx: &Ctx<'_>,
    function: &str,
    args: Vec<Value>,
    budget: &ResourceBudget,
) -> Result<(), String> {
    let function: Function = ctx
        .eval(function)
        .catch(ctx)
        .map_err(|error| error.to_string())?;
    let mut values = Args::new(ctx.clone(), args.len());
    for arg in args {
        budget
            .validate_json(&arg, "component action")
            .map_err(|error| error.to_string())?;
        values
            .push_arg(
                ctx.json_parse(arg.to_string())
                    .map_err(|error| error.to_string())?,
            )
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

impl ScriptContext {
    /// Runs a JS or erasable TS component in its own bounded QuickJS context.
    /// Templates read its JSON model and dispatch synchronous actions; the
    /// `mesh` API reaches services, events and timers through a Luau bridge.
    pub fn execute_javascript_component(
        &mut self,
        script: &ScriptBlock,
        expressions: &[SharedCompiledExpression],
    ) -> Result<(), ScriptError> {
        let source = if script.lang == ScriptLang::TypeScript {
            strip_types(&script.source)?
        } else {
            script.source.clone()
        };
        let specs = service_specs(&source);
        self.ensure_initialized()?;
        let budget = self.realm_policy.budget();
        let runtime = Runtime::new().map_err(|error| ScriptError::InitFailed(error.to_string()))?;
        runtime.set_memory_limit(budget.config().memory_limit as usize);
        runtime.set_max_stack_size(512 * 1024);
        let interrupts = budget.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || interrupts.checkpoint().is_err())));
        let context =
            Context::full(&runtime).map_err(|error| ScriptError::InitFailed(error.to_string()))?;
        context
            .with(|ctx| {
                ctx.eval::<(), _>(PRELUDE)
                    .catch(&ctx)
                    .map_err(|error| error.to_string())
            })
            .map_err(ScriptError::InitFailed)?;
        let persistent = Arc::new(AtomicBool::new(false));
        let api = self.javascript_api(context, budget, source, Arc::clone(&persistent))?;
        self.env()
            .raw_set("__mesh_js", api)
            .map_err(|error| ScriptError::InitFailed(error.to_string()))?;
        self.compile_and_execute_component_with_compiled(&bridge_source(&specs), &[], expressions)
    }

    fn javascript_api(
        &self,
        context: Context,
        budget: ResourceBudget,
        source: String,
        persistent: Arc<AtomicBool>,
    ) -> Result<mlua::Table, ScriptError> {
        let lua = self.lua();
        let err = |error: mlua::Error| ScriptError::InitFailed(error.to_string());
        let api = lua.create_table().map_err(err)?;

        let (ctx_init, budget_init, persistent_init) =
            (context.clone(), budget.clone(), Arc::clone(&persistent));
        let init = lua
            .create_function(move |lua, snapshots: mlua::Table| {
                let _guard = budget_init.begin_callback();
                let mut views = serde_json::Map::new();
                for pair in snapshots.pairs::<String, String>() {
                    let (name, snapshot) = pair?;
                    let snapshot: Value =
                        serde_json::from_str(&snapshot).map_err(mlua::Error::external)?;
                    views.insert(name, snapshot);
                }
                ctx_init
                    .with(|ctx| {
                        call_js(&ctx, "__mesh_boot", vec![Value::Object(views)], &budget_init)?;
                        ctx.eval::<(), _>(source.as_bytes())
                            .catch(&ctx)
                            .map_err(|error| error.to_string())?;
                        let hooks: bool = ctx
                            .eval("typeof saveState === 'function' && typeof restoreState === 'function'")
                            .catch(&ctx)
                            .map_err(|error| error.to_string())?;
                        persistent_init.store(hooks, Ordering::Relaxed);
                        publish(lua, &ctx, &budget_init)
                    })
                    .map_err(mlua::Error::runtime)
            })
            .map_err(err)?;
        api.raw_set("init", init).map_err(err)?;

        let (ctx_call, budget_call) = (context.clone(), budget.clone());
        let call = lua
            .create_function(move |lua, (entry, args): (String, MultiValue)| {
                if !ENTRIES.contains(&entry.as_str()) {
                    return Err(mlua::Error::runtime(format!("unknown component entry {entry}")));
                }
                let _guard = budget_call.begin_callback();
                let args = if entry == "__mesh_update" {
                    // Snapshots arrive as one JSON document per service.
                    let mut views = serde_json::Map::new();
                    if let Some(mlua::Value::Table(snapshots)) = args.into_iter().next() {
                        for pair in snapshots.pairs::<String, String>() {
                            let (name, snapshot) = pair?;
                            views.insert(
                                name,
                                serde_json::from_str(&snapshot).map_err(mlua::Error::external)?,
                            );
                        }
                    }
                    vec![Value::Object(views)]
                } else {
                    args.into_iter()
                        .map(|arg| lua_json(lua, arg))
                        .collect::<mlua::Result<Vec<Value>>>()?
                };
                ctx_call
                    .with(|ctx| {
                        call_js(&ctx, &entry, args, &budget_call)?;
                        publish(lua, &ctx, &budget_call)
                    })
                    .map_err(mlua::Error::runtime)
            })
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

        let (ctx_restore, budget_restore) = (context.clone(), budget.clone());
        let restore = lua
            .create_function(move |lua, saved: String| {
                let _guard = budget_restore.begin_callback();
                let decoded: Value = serde_json::from_str(&saved).map_err(mlua::Error::external)?;
                ctx_restore
                    .with(|ctx| {
                        call_js(&ctx, "restoreState", vec![decoded], &budget_restore)
                            .map_err(|error| error.replace("component callbacks", "restoreState"))?;
                        publish(lua, &ctx, &budget_restore)
                    })
                    .map_err(mlua::Error::runtime)
            })
            .map_err(err)?;
        api.raw_set("restore", restore).map_err(err)?;

        let (ctx_save, budget_save) = (context, budget);
        let save = lua
            .create_function(move |lua, ()| {
                let _guard = budget_save.begin_callback();
                ctx_save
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
                    .map_err(mlua::Error::runtime)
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
    fn only_string_literal_mesh_specs_are_imported_once() {
        let specs = service_specs(
            r#"const a = mesh.use("mesh.audio@>=1.0");
               const b = mesh.use( 'mesh.media' );
               const c = mesh.use(`mesh.audio@>=1.0`);
               const d = mesh.use(name);
               const e = mesh.use(`mesh.${x}`);
               const f = mesh.use("other.thing");"#,
        );
        assert_eq!(specs, ["mesh.audio@>=1.0", "mesh.media"]);
        let bridge = bridge_source(&specs);
        assert!(bridge.contains(r#"services["mesh.audio"] = require("mesh.audio@>=1.0")"#));
        assert!(bridge.contains(r#"services["mesh.media"] = require("mesh.media")"#));
    }
}

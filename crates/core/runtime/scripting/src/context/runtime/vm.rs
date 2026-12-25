use super::super::element_ref::ElementMetricsStore;
use crate::policy::RuntimePolicy;
use crate::pool;
use mesh_core_service::InterfaceResolution;
use mlua::{Function, Lua, Table};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};

#[derive(Debug, Default)]
pub(super) struct SharedInterfaceBindings {
    pub(super) bindings: HashMap<String, InterfaceResolution>,
    pub(super) generation: u64,
}

#[derive(Debug, Default)]
pub(super) struct TemplateExpressionCache {
    pub(super) template_member_reads: HashSet<String>,
    pub(super) member_reads: HashMap<String, Vec<String>>,
    pub(super) values: HashMap<String, super::template::ExpressionValue>,
    pub(super) service_reads: HashMap<String, HashSet<(String, String)>>,
    /// Function calls can capture lexical dependencies that the expression
    /// environment cannot observe, so any public change may affect them.
    pub(super) opaque_expressions: HashSet<String>,
    pub(super) hits: u64,
    /// Bound closures and member-read tables by source, so an evaluation
    /// needs no Lua string to find them. Valid until the expressions are
    /// reinstalled or the script reloads.
    pub(super) handles: HashMap<String, TemplateExpressionHandle>,
}

#[derive(Debug, Clone)]
pub(super) struct TemplateExpressionHandle {
    pub(super) closure: Function,
    pub(super) member_reads: Option<Table>,
    /// The member-read table's version when `member_reads` above was last
    /// copied into [`TemplateExpressionCache::member_reads`].
    pub(super) synced_member_reads_version: Option<i64>,
}

/// Whether `source` declares `name` with `local` (`local name`, `local a, name`
/// or `local function name`). A conservative lexical scan: it may also match
/// a nested local, which only adds a harmless re-declaration.
fn declares_local(source: &str, name: &str) -> bool {
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut rest = source;
    while let Some(index) = rest.find("local") {
        let before_ok = rest[..index].chars().next_back().is_none_or(|c| !is_ident(c));
        rest = &rest[index + "local".len()..];
        if !before_ok || rest.chars().next().is_some_and(is_ident) {
            continue;
        }
        let mut names = rest.trim_start();
        if let Some(after) = names.strip_prefix("function") {
            if after.chars().next().is_some_and(is_ident) {
                continue;
            }
            let declared: String = after.trim_start().chars().take_while(|&c| is_ident(c)).collect();
            if declared == name {
                return true;
            }
            continue;
        }
        let end = names.find(['=', '\n']).unwrap_or(names.len());
        names = &names[..end];
        if names
            .split(',')
            .map(|part| part.trim().split(':').next().unwrap_or("").trim())
            .map(|part| part.split('<').next().unwrap_or("").trim())
            .any(|declared| declared == name)
        {
            return true;
        }
    }
    false
}

/// Append each template expression to the component source as a closure, so
/// it resolves the component's lexical locals. The host later binds each
/// closure's environment; see [`install_template_expressions`]. The source is
/// preceded by blank lines so Luau numbers its lines from `first_line`.
pub(super) fn component_source_with_compiled_template_expressions(
    source: &str,
    first_line: usize,
    expressions: &[mesh_core_expression::SharedCompiledExpression],
    loop_variables: &[String],
) -> String {
    let shadowed = loop_variables
        .iter()
        .filter(|name| declares_local(source, name))
        .collect::<Vec<_>>();
    let padding = first_line.saturating_sub(1);
    let mut combined = String::with_capacity(padding + source.len() + expressions.len() * 64);
    combined.extend(std::iter::repeat_n('\n', padding));
    combined.push_str(source);
    combined.push_str("\n__mesh_template_expressions = {}\n");
    for expression in expressions {
        let source = expression.source();
        let key = serde_json::to_string(source).expect("template expression string");
        combined.push_str("__mesh_template_expressions[");
        combined.push_str(&key);
        combined.push_str("] = function() ");
        // A script local is a lexical upvalue and would win over the
        // environment's per-call locals, so a loop variable of the same name
        // is re-declared from them. The outer name is the fallback. Members
        // already resolve through the environment and are left alone, so a
        // handler can still assign them.
        for name in expression.referenced_identifiers() {
            if shadowed.iter().any(|shadowed| *shadowed == name) {
                combined.push_str(&format!("local {name} = __mesh_pick(\"{name}\", {name}) "));
            }
        }
        combined.push_str("return (");
        combined.push_str(source);
        combined.push_str(") end\n");
    }
    combined
}

/// Binds template-expression closures. It runs in an empty environment and
/// receives the component `_ENV` as an argument, so neither it nor the
/// expressions need `getfenv`/`setfenv`. Each expression's environment
/// resolves call locals first, then records the component member it read.
/// The `style:` directive helper is a raw field of that environment, so
/// calling it records no member read.
const TEMPLATE_EXPRESSION_FACTORY: &str = r#"
local component_env, setmetatable, pcall, error, pack, unpack, style_declaration_name = ...
local no_locals = {}
local function style_declaration(name, value)
  if value == nil or value == false then return "" end
  return name .. ": " .. value .. "; "
end
return function(member_reads)
  local current = no_locals
  local recording = true
  local function pick(name, fallback)
    local value = current[name]
    if value ~= nil then return value end
    return fallback
  end
  local env = setmetatable({ [style_declaration_name] = style_declaration, __mesh_pick = pick }, { __index = function(_, name)
    local value = current[name]
    if value ~= nil then return value end
    if recording and member_reads[name] == nil then
      member_reads[name] = true
      member_reads[0] = (member_reads[0] or 0) + 1
    end
    return component_env[name]
  end, __newindex = function(_, name, value)
    if current[name] ~= nil then current[name] = value else component_env[name] = value end
  end })
  return env, function(expression)
    return function(locals)
      local previous = current
      current = locals or no_locals
      local value = expression()
      current = previous
      return value
    end
  end, function(callback, locals)
    return function(...)
      local previous = current
      current = locals or no_locals
      local previous_recording = recording
      recording = false
      local returned = pack(pcall(callback, ...))
      current = previous
      recording = previous_recording
      if not returned[1] then error(returned[2], 0) end
      return unpack(returned, 2, returned.n)
    end
  end
end
"#;

/// Rebind the closures the component source installed in
/// `__mesh_template_expressions` to their per-expression environments, and
/// install `__mesh_template_expression_member_reads`, keyed by source. Each
/// member-read table counts its recorded names under key `0`, so the host can
/// tell whether it changed without walking it.
pub(super) fn install_template_expressions(
    lua: &Lua,
    env: &Table,
    expressions: &[mesh_core_expression::SharedCompiledExpression],
) -> mlua::Result<()> {
    let all_member_reads = lua.create_table()?;
    let callback_binders = lua.create_table()?;
    env.raw_set("__mesh_template_callback_binders", callback_binders.clone())?;
    env.raw_set(
        "__mesh_template_expression_member_reads",
        all_member_reads.clone(),
    )?;
    if expressions.is_empty() {
        return Ok(());
    }
    let closures: Table = env.raw_get("__mesh_template_expressions")?;
    let factory: Function = crate::policy::load_cached(lua, TEMPLATE_EXPRESSION_FACTORY)
        .set_name("=mesh:template-expression")
        .set_environment(lua.create_table()?)
        .call((
            env.clone(),
            lua.globals().get::<Function>("setmetatable")?,
            lua.globals().get::<Function>("pcall")?,
            lua.globals().get::<Function>("error")?,
            lua.globals()
                .get::<Table>("table")?
                .get::<Function>("pack")?,
            lua.globals()
                .get::<Table>("table")?
                .get::<Function>("unpack")?,
            mesh_core_expression::STYLE_DECLARATION_HELPER,
        ))?;
    for expression in expressions {
        let source = expression.source();
        let closure: Function = closures.raw_get(source)?;
        let member_reads = lua.create_table()?;
        let (expression_env, bind, bind_callback): (Table, Function, Function) =
            factory.call(member_reads.clone())?;
        callback_binders.raw_set(source, bind_callback)?;
        closure.set_environment(expression_env)?;
        closures.raw_set(source, bind.call::<Function>(closure)?)?;
        all_member_reads.raw_set(source, member_reads)?;
    }
    Ok(())
}

/// Backing VM for a [`ScriptContext`].
///
/// Cheap handle to a thread-owned Luau realm. Per-context `_ENV` tables are the
/// isolation boundary; all contexts initialized on one thread share the VM and
/// its standard-library heap.
#[derive(Debug)]
pub(super) struct ScriptVm(pub(super) Lua);

impl ScriptVm {
    pub(super) fn lua(&self) -> &Lua {
        &self.0
    }
}

/// An opaque handle to the current thread's shared frontend Lua realm.
///
/// Every frontend surface created on the thread receives a clone of the same
/// sandboxed VM. Component `_ENV` tables keep globals, host channels, and
/// subscriptions isolated; sharing the realm enables live `bind:this` calls
/// without per-surface standard-library allocation.
#[derive(Clone, Debug)]
pub struct SurfaceVm {
    pub(super) lua: Lua,
    pub(super) policy: RuntimePolicy,
    pub(super) element_metrics: Arc<Mutex<ElementMetricsStore>>,
}

impl SurfaceVm {
    /// Clone the current thread's sandboxed realm for a frontend surface.
    pub fn new() -> Self {
        Self {
            lua: pool::thread_vm(),
            policy: pool::thread_policy(),
            element_metrics: Arc::new(Mutex::new(ElementMetricsStore::default())),
        }
    }

    pub(crate) fn handle(&self) -> Lua {
        self.lua.clone()
    }

    pub(crate) fn policy(&self) -> RuntimePolicy {
        self.policy.clone()
    }
}

impl Default for SurfaceVm {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) fn json_value_fingerprint(value: &Value) -> u64 {
    // Fixed seeds: equal payloads must hash alike on every thread.
    let mut hasher =
        ahash::RandomState::with_seeds(0x6d65_7368, 0x7061_796c, 0x6f61_64, 0x65).build_hasher();
    hash_json_value(value, &mut hasher);
    hasher.finish()
}

fn hash_json_value(value: &Value, hasher: &mut impl Hasher) {
    match value {
        Value::Null => 0u8.hash(hasher),
        Value::Bool(value) => {
            1u8.hash(hasher);
            value.hash(hasher);
        }
        Value::Number(value) => {
            2u8.hash(hasher);
            if let Some(value) = value.as_i64() {
                0u8.hash(hasher);
                value.hash(hasher);
            } else if let Some(value) = value.as_u64() {
                1u8.hash(hasher);
                value.hash(hasher);
            } else if let Some(value) = value.as_f64() {
                2u8.hash(hasher);
                value.to_bits().hash(hasher);
            } else {
                3u8.hash(hasher);
                value.to_string().hash(hasher);
            }
        }
        Value::String(value) => {
            3u8.hash(hasher);
            value.hash(hasher);
        }
        Value::Array(values) => {
            4u8.hash(hasher);
            values.len().hash(hasher);
            for value in values {
                hash_json_value(value, hasher);
            }
        }
        Value::Object(map) => {
            5u8.hash(hasher);
            map.len().hash(hasher);
            for (key, value) in map {
                key.hash(hasher);
                hash_json_value(value, hasher);
            }
        }
    }
}

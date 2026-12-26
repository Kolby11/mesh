use super::super::lookup::lua_value_to_string;
use super::super::proxy::create_event_channel;
use super::LocaleCell;
use crate::policy::ResourceBudget;
use mesh_core_locale::LocalizedTextResolution;
use mlua::{Function, Lua, MultiValue, Table, Value as LuaValue, Variadic};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

pub(super) fn is_lifecycle_handler(name: &str) -> bool {
    matches!(name, "init" | "render" | "mount" | "unmount" | "onRender")
}

pub(super) fn is_proxyable_lua_scalar(value: &LuaValue) -> bool {
    matches!(
        value,
        LuaValue::Boolean(_) | LuaValue::Integer(_) | LuaValue::Number(_) | LuaValue::String(_)
    )
}

/// A hash of everything about a Lua value that `from_value` reads when it
/// converts the value to JSON, walking tables through the raw stack instead of
/// converting each entry. Equal fingerprints mean the value converts to the
/// same JSON as before, up to hash collisions; a table iterated in another
/// order hashes differently, which only costs a conversion. `None` for values
/// too deep to walk.
///
/// Luau cannot modify a frozen (`table.freeze`) table, so a frozen table whose
/// nested tables are all frozen keeps its fingerprint for its lifetime. Those
/// fingerprints are cached in a weak-keyed registry table and reused without
/// walking the table again; the host must never clear a table's readonly flag.
pub(super) fn lua_value_fingerprint(lua: &Lua, value: &LuaValue) -> Option<u64> {
    let mut fingerprint = None;
    // SAFETY: the closure reads the value passed as its single argument,
    // touches no table but the fingerprint cache, and empties its stack frame
    // so it returns no values.
    let result = unsafe {
        lua.exec_raw::<()>(value, |state| {
            fingerprint = raw_fingerprint::value(state, 1);
            mlua::ffi::lua_settop(state, 0);
        })
    };
    result.ok().and(fingerprint)
}

mod raw_fingerprint {
    use mlua::ffi;
    use std::ffi::{c_int, c_void};
    use std::hash::{BuildHasher, Hasher};

    const MAX_DEPTH: u32 = 64;
    const CACHE_KEY: &std::ffi::CStr = c"mesh.frozen_table_fingerprints";

    type FingerprintHasher = ahash::AHasher;

    pub(super) unsafe fn value(state: *mut ffi::lua_State, index: c_int) -> Option<u64> {
        unsafe {
            let cache = frozen_cache(state)?;
            let mut hasher = new_hasher();
            let mut frozen = true;
            walk(state, index, cache, 0, &mut hasher, &mut frozen)?;
            Some(hasher.finish())
        }
    }

    fn new_hasher() -> FingerprintHasher {
        ahash::RandomState::with_seeds(0x6d65_7368, 0x6670, 0x7461_626c, 0x65).build_hasher()
    }

    /// Push the cache table and return its absolute stack index.
    unsafe fn frozen_cache(state: *mut ffi::lua_State) -> Option<c_int> {
        unsafe {
            if ffi::lua_checkstack(state, 8) == 0 {
                return None;
            }
            if ffi::lua_rawgetfield(state, ffi::LUA_REGISTRYINDEX, CACHE_KEY.as_ptr())
                != ffi::LUA_TTABLE
            {
                ffi::lua_pop(state, 1);
                ffi::lua_createtable(state, 0, 0);
                ffi::lua_createtable(state, 0, 1);
                ffi::lua_pushstring(state, c"k".as_ptr());
                ffi::lua_setfield(state, -2, c"__mode".as_ptr());
                ffi::lua_setmetatable(state, -2);
                ffi::lua_pushvalue(state, -1);
                ffi::lua_setfield(state, ffi::LUA_REGISTRYINDEX, CACHE_KEY.as_ptr());
            }
            Some(ffi::lua_gettop(state))
        }
    }

    /// Hash the value at absolute `index`. `frozen` is cleared when the value
    /// can change without a new value being stored in its place.
    unsafe fn walk(
        state: *mut ffi::lua_State,
        index: c_int,
        cache: c_int,
        depth: u32,
        hasher: &mut FingerprintHasher,
        frozen: &mut bool,
    ) -> Option<()> {
        unsafe {
            match ffi::lua_type(state, index) {
                ffi::LUA_TNIL => hasher.write_u8(0),
                ffi::LUA_TBOOLEAN => {
                    hasher.write_u8(1);
                    hasher.write_u8(ffi::lua_toboolean(state, index) as u8);
                }
                ffi::LUA_TNUMBER => {
                    hasher.write_u8(2);
                    hasher.write_u64(ffi::lua_tonumber(state, index).to_bits());
                }
                ffi::LUA_TSTRING => {
                    let mut len = 0;
                    let bytes = ffi::lua_tolstring(state, index, &mut len);
                    hasher.write_u8(3);
                    hasher.write_usize(len);
                    hasher.write(std::slice::from_raw_parts(bytes.cast::<u8>(), len));
                }
                ffi::LUA_TTABLE => {
                    if depth >= MAX_DEPTH || ffi::lua_checkstack(state, 4) == 0 {
                        return None;
                    }
                    table(state, index, cache, depth, hasher, frozen)?;
                }
                ffi::LUA_TVECTOR => {
                    let components = ffi::lua_tovector(state, index);
                    hasher.write_u8(5);
                    for offset in 0..3 {
                        hasher.write_u32((*components.add(offset)).to_bits());
                    }
                }
                ffi::LUA_TBUFFER => {
                    let mut len = 0;
                    let bytes = ffi::lua_tobuffer(state, index, &mut len);
                    hasher.write_u8(6);
                    hasher.write_usize(len);
                    hasher.write(std::slice::from_raw_parts(bytes.cast::<u8>(), len));
                    *frozen = false;
                }
                kind => {
                    if kind == ffi::LUA_TUSERDATA {
                        *frozen = false;
                    }
                    hasher.write_u8(7);
                    hasher.write_i32(kind);
                    hasher.write_usize(ffi::lua_topointer(state, index) as usize);
                }
            }
            Some(())
        }
    }

    unsafe fn table(
        state: *mut ffi::lua_State,
        index: c_int,
        cache: c_int,
        depth: u32,
        hasher: &mut FingerprintHasher,
        frozen: &mut bool,
    ) -> Option<()> {
        unsafe {
            let readonly = ffi::lua_getreadonly(state, index) != 0;
            if readonly {
                ffi::lua_pushvalue(state, index);
                if ffi::lua_rawget(state, cache) == ffi::LUA_TLIGHTUSERDATA {
                    let cached = ffi::lua_tolightuserdata(state, -1) as usize as u64;
                    ffi::lua_pop(state, 1);
                    hasher.write_u8(4);
                    hasher.write_u64(cached);
                    return Some(());
                }
                ffi::lua_pop(state, 1);
            } else {
                *frozen = false;
            }
            let mut own = new_hasher();
            let mut own_frozen = readonly;
            // `from_value` encodes a table with a nonzero border or the array
            // metatable as an array of that length, so both decide its JSON.
            own.write_usize(ffi::lua_objlen(state, index));
            if ffi::lua_getmetatable(state, index) != 0 {
                own.write_usize(ffi::lua_topointer(state, -1) as usize);
                ffi::lua_pop(state, 1);
            } else {
                own.write_usize(0);
            }
            ffi::lua_pushnil(state);
            while ffi::lua_next(state, index) != 0 {
                let top = ffi::lua_gettop(state);
                let entry = walk(state, top - 1, cache, depth + 1, &mut own, &mut own_frozen)
                    .and_then(|()| walk(state, top, cache, depth + 1, &mut own, &mut own_frozen));
                if entry.is_none() {
                    ffi::lua_pop(state, 2);
                    return None;
                }
                ffi::lua_pop(state, 1);
            }
            let fingerprint = own.finish();
            if own_frozen {
                ffi::lua_pushvalue(state, index);
                ffi::lua_pushlightuserdata(state, fingerprint as usize as *mut c_void);
                ffi::lua_rawset(state, cache);
            } else {
                *frozen = false;
            }
            hasher.write_u8(4);
            hasher.write_u64(fingerprint);
            Some(())
        }
    }
}

pub(super) fn lua_scalar_matches_json(lua_value: &LuaValue, json_value: &Value) -> bool {
    match (lua_value, json_value) {
        (LuaValue::Boolean(left), Value::Bool(right)) => left == right,
        (LuaValue::Integer(left), Value::Number(right)) => right.as_i64() == Some(*left),
        (LuaValue::Number(left), Value::Number(right)) => {
            right.as_f64().is_some_and(|right| left == &right)
        }
        (LuaValue::String(left), Value::String(right)) => left
            .to_str()
            .ok()
            .is_some_and(|left| left.as_ref() == right),
        _ => false,
    }
}

pub(super) fn is_reserved_runtime_hook(name: &str) -> bool {
    is_lifecycle_handler(name)
}

/// Gate for the live `bind:this` proxy: hide host internals so only the child's
/// public values and functions cross the boundary. `denylist` is the child's
/// `builtin_globals` (`self`, `module`, `mesh`, `require`, the `__mesh_*`
/// sentinels installed before user script execution).
pub(super) fn is_denied_binding_key(key: &str, denylist: &HashSet<String>) -> bool {
    key.starts_with("__") || is_reserved_runtime_hook(key) || denylist.contains(key)
}

/// Wraps a value read through a live `bind:this` proxy. Functions become
/// forwarding closures and tables become read-through proxies, recursively,
/// so the parent never holds the child's own function or table values. Every
/// call or write through a wrapper runs `mark`, which flags the child for a
/// state resync. An interface proxy or a table of the child's `mesh` API reads
/// as nil: both act with the child's grants, not the parent's. Runs in an empty environment; its globals arrive as arguments.
const LIVE_BINDING_WRAPPER: &str = r#"
local setmetatable, next, type, rawget, pack, unpack, mark, invoke, host = ...
local wrap
local function granted(value)
  return type(value) == "table" and (host[value] or rawget(value, "__mesh_interface_proxy"))
end
local function results(...)
  local values = pack(...)
  for index = 1, values.n do
    if granted(values[index]) then values[index] = nil end
  end
  return unpack(values, 1, values.n)
end
wrap = function(value)
  local kind = type(value)
  if kind == "function" then
    return function(...)
      return results(invoke(value, ...))
    end
  elseif kind ~= "table" then
    return value
  elseif granted(value) then
    return nil
  end
  return setmetatable({}, {
    __index = function(_, key) return wrap(value[key]) end,
    __newindex = function(_, key, next_value)
      mark()
      value[key] = next_value
    end,
    __len = function() return #value end,
    __iter = function()
      local key
      return function()
        local item
        key, item = next(value, key)
        if key == nil then return nil end
        return key, wrap(item)
      end
    end,
    __metatable = false,
  })
end
return wrap
"#;

/// Build the deep wrapper for one live binding; see [`LIVE_BINDING_WRAPPER`].
pub(super) fn live_binding_wrapper(
    lua: &Lua,
    accessed: Arc<AtomicBool>,
    child_budget: ResourceBudget,
    realm_budget: ResourceBudget,
    child_env: &Table,
) -> mlua::Result<Function> {
    let globals = lua.globals();
    let host = lua.create_table()?;
    if let LuaValue::Table(mesh) = child_env.raw_get("mesh")? {
        for entry in mesh.pairs::<LuaValue, LuaValue>() {
            if let (_, LuaValue::Table(api)) = entry? {
                host.raw_set(api, true)?;
            }
        }
        host.raw_set(mesh, true)?;
    }
    let table = globals.get::<Table>("table")?;
    let mark_accessed = Arc::clone(&accessed);
    let mark = lua.create_function(move |_, ()| {
        mark_accessed.store(true, Ordering::Release);
        Ok(())
    })?;
    let invoke = lua.create_function(move |lua, (target, args): (Function, Variadic<LuaValue>)| {
        accessed.store(true, Ordering::Release);
        let guard = child_budget.begin_context_callback(&realm_budget, lua);
        let result = target.call::<MultiValue>(args)?;
        guard.finish().map_err(mlua::Error::external)?;
        Ok(result)
    })?;
    crate::policy::load_cached(lua, LIVE_BINDING_WRAPPER)
        .set_name("=mesh:live-binding")
        .set_environment(lua.create_table()?)
        .call((
            globals.get::<Function>("setmetatable")?,
            globals.get::<Function>("next")?,
            globals.get::<Function>("type")?,
            globals.get::<Function>("rawget")?,
            table.get::<Function>("pack")?,
            table.get::<Function>("unpack")?,
            mark,
            invoke,
            host,
        ))
}

/// Resolve (or lazily create) a `self.<Event>` channel.
///
/// The registry lives on the per-instance `_ENV` table (`scope`) so two
/// instances of the same component keep independent `self` channels when they
/// share one thread VM.
pub(super) fn self_event_channel(
    lua: &Lua,
    scope: &Table,
    event_name: &str,
) -> mlua::Result<Table> {
    let registry = match scope.raw_get::<LuaValue>("__mesh_self_event_channels")? {
        LuaValue::Table(table) => table,
        _ => {
            let table = lua.create_table()?;
            scope.raw_set("__mesh_self_event_channels", table.clone())?;
            table
        }
    };
    match registry.raw_get::<LuaValue>(event_name)? {
        LuaValue::Table(channel) => Ok(channel),
        _ => {
            let channel = create_event_channel(lua, None, None)?;
            registry.raw_set(event_name, channel.clone())?;
            Ok(channel)
        }
    }
}

/// Wrap a child's `self.<Event>` channel for a parent holding a live
/// `bind:this` reference to that child.
///
/// The parent subscribes with a closure over its own `_ENV` and the child fires
/// it synchronously in the shared VM, so the parent's Lua state changes without
/// the shell dispatching a handler and its Rust-side state would stay stale.
/// Wrapping each registered callback flags the *parent* as externally accessed
/// when the callback runs, which is what the post-handler neighbour resync
/// keys on — the mirror of the wrapper in the proxy's `__index`, which flags
/// the *child*.
///
/// Everything but `on`/`subscribe` falls through to the real channel, so both
/// sides share one subscriber list. Wrappers are memoized per event name.
pub(super) fn parent_subscription_channel(
    lua: &Lua,
    channel: &Table,
    wrappers: &Table,
    event_name: &str,
    parent_accessed: &Arc<AtomicBool>,
    parent_budget: &ResourceBudget,
    realm_budget: &ResourceBudget,
) -> mlua::Result<Table> {
    if let LuaValue::Table(existing) = wrappers.raw_get::<LuaValue>(event_name)? {
        return Ok(existing);
    }

    let wrapper = lua.create_table()?;
    let meta = lua.create_table()?;
    meta.set("__index", channel.clone())?;
    wrapper.set_metatable(Some(meta))?;

    let target = channel.clone();
    let accessed = Arc::clone(parent_accessed);
    let parent_budget = parent_budget.clone();
    let realm_budget = realm_budget.clone();
    let subscribe = lua.create_function(move |lua, (_wrapper, callback): (Table, Function)| {
        let accessed = Arc::clone(&accessed);
        let parent_budget = parent_budget.clone();
        let realm_budget = realm_budget.clone();
        let tracked = lua.create_function(move |lua, args: Variadic<LuaValue>| {
            accessed.store(true, Ordering::Release);
            let guard = parent_budget.begin_context_callback(&realm_budget, lua);
            let result = callback.call::<MultiValue>(args)?;
            guard.finish().map_err(mlua::Error::external)?;
            Ok(result)
        })?;
        target
            .get::<Function>("subscribe")?
            .call::<LuaValue>((target.clone(), tracked))
    })?;
    wrapper.set("subscribe", subscribe.clone())?;
    wrapper.set("on", subscribe)?;

    wrappers.raw_set(event_name, wrapper.clone())?;
    Ok(wrapper)
}

pub(super) fn create_i18n_library(
    lua: &Lua,
    locale_cell: Arc<Mutex<LocaleCell>>,
    localized_misses: Arc<Mutex<Vec<LocalizedTextResolution>>>,
) -> mlua::Result<Table> {
    let exports = lua.create_table()?;
    let empty_args = HashMap::new();
    exports.set(
        "t",
        lua.create_function(move |lua, (key, values): (LuaValue, Option<Table>)| {
            let string_key;
            let converted_key;
            let key = match key {
                LuaValue::String(ref value) => {
                    string_key = value.to_str()?;
                    string_key.as_ref()
                }
                other => {
                    converted_key = lua_value_to_string(other);
                    converted_key.as_str()
                }
            };
            let mut call_args;
            let args = if let Some(values) = values {
                call_args = HashMap::new();
                for pair in values.pairs::<String, LuaValue>() {
                    let (name, value) = pair?;
                    call_args.insert(name, lua_value_to_string(value));
                }
                &call_args
            } else {
                &empty_args
            };
            let resolver = Arc::clone(&locale_cell.lock().unwrap().resolver);
            if let Some(text) = resolver.translate_with(key, args) {
                return lua.create_string(text.as_bytes());
            }
            let miss = LocalizedTextResolution::missing(
                resolver.module_id(),
                key,
                None,
                resolver.snapshot_revision(),
            );
            let text = lua.create_string(&miss.text);
            localized_misses.lock().unwrap().push(miss);
            text
        })?,
    )?;
    Ok(exports)
}

pub(super) fn resolve_host_api(mesh: &Table, module: &str) -> mlua::Result<Option<Table>> {
    if module.contains('@') {
        return Ok(None);
    }
    let Some(api_name) = module.strip_prefix("mesh.") else {
        return Ok(None);
    };
    match api_name {
        "events" | "ui" | "log" | "popover" | "locale" => mesh.get(api_name).map(Some),
        _ => Ok(None),
    }
}

pub(super) fn is_component_definition_specifier(module: &str) -> bool {
    module.ends_with(".mesh")
        || module.starts_with("./")
        || module.starts_with("../")
        || (module.starts_with("@") && !module[1..].contains('@'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LocaleBoundState, ScriptState};
    use mesh_core_elements::VariableStore;
    use mesh_core_locale::{LocaleEngine, compile_catalog};
    use std::hint::black_box;
    use std::time::Instant;

    #[test]
    fn table_fingerprints_follow_converted_content() {
        let lua = Lua::new();
        let fingerprint = |source: &str| {
            let value: LuaValue = lua.load(source).eval().unwrap();
            lua_value_fingerprint(&lua, &value)
        };
        assert_eq!(
            fingerprint("{ 1, 2, { a = 'x' } }"),
            fingerprint("{ 1, 2, { a = 'x' } }")
        );
        assert_ne!(fingerprint("{ 1, 2 }"), fingerprint("{ 1, 2.5 }"));
        assert_ne!(fingerprint("{ a = 1 }"), fingerprint("{ a = '1' }"));
        assert_ne!(fingerprint("{}"), fingerprint("{ {} }"));
        assert_eq!(
            fingerprint("table.freeze({ table.freeze({ 1 }) })"),
            fingerprint("{ { 1 } }"),
            "frozenness is not content"
        );
        let frozen: LuaValue = lua
            .load("table.freeze({ table.freeze({ 1 }) })")
            .eval()
            .unwrap();
        assert_eq!(
            lua_value_fingerprint(&lua, &frozen),
            lua_value_fingerprint(&lua, &frozen),
            "a cached frozen table hashes as its walk did"
        );
        let deep = (0..80).fold(String::from("1"), |inner, _| format!("{{ {inner} }}"));
        assert_eq!(fingerprint(&deep), None);
    }

    /// The launcher's per-keystroke fingerprint: 300 six-field rows, walked
    /// by the former `for_each`/SipHash walk, the raw-stack walk, and the raw
    /// walk over a fresh list of frozen rows.
    #[test]
    #[ignore = "release-only fingerprint workload"]
    fn launcher_rows_fingerprint_workload() {
        fn previous(value: &LuaValue, hasher: &mut std::collections::hash_map::DefaultHasher) {
            use std::hash::Hash;
            match value {
                LuaValue::Nil => 0u8.hash(hasher),
                LuaValue::Boolean(value) => (1u8, *value).hash(hasher),
                LuaValue::Integer(value) => (2u8, *value).hash(hasher),
                LuaValue::Number(value) => (3u8, value.to_bits()).hash(hasher),
                LuaValue::String(value) => {
                    4u8.hash(hasher);
                    value.as_bytes().hash(hasher);
                }
                LuaValue::Table(table) => {
                    5u8.hash(hasher);
                    table
                        .for_each::<LuaValue, LuaValue>(|key, value| {
                            previous(&key, hasher);
                            previous(&value, hasher);
                            Ok(())
                        })
                        .unwrap();
                }
                other => (7u8, other.to_pointer() as usize).hash(hasher),
            }
        }
        const ROUNDS: usize = 2_000;
        let lua = Lua::new();
        let rows = |freeze: bool| -> Table {
            lua.load(
                "local freeze = ...\n\
                 local wrap = freeze and table.freeze or function(t) return t end\n\
                 local rows = {}\n\
                 for index = 1, 300 do\n\
                     rows[index] = wrap({ id = 'app-' .. index, name = 'Application ' .. index,\n\
                         icon = '/usr/share/icons/app-' .. index .. '.png', has_file = true,\n\
                         running = index % 7 == 0, status = 'Installed' })\n\
                 end\n\
                 return rows",
            )
            .call(freeze)
            .unwrap()
        };
        let mutable = LuaValue::Table(rows(false));
        let frozen = rows(true);
        let fresh_list = lua
            .load("local rows = ... local list = table.create(#rows) for i, row in rows do list[i] = row end return list")
            .into_function()
            .unwrap();
        let time = |label: &str, run: &dyn Fn() -> u64| {
            let mut samples = Vec::new();
            for _ in 0..5 {
                let started = Instant::now();
                let mut checksum = 0u64;
                for _ in 0..ROUNDS {
                    checksum = checksum.wrapping_add(run());
                }
                black_box(checksum);
                samples.push(started.elapsed().as_secs_f64() * 1e6 / ROUNDS as f64);
            }
            samples.sort_by(f64::total_cmp);
            eprintln!("{label}: {samples:.1?} us per 300-row fingerprint");
        };
        time("previous for_each/SipHash walk", &|| {
            use std::hash::Hasher;
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            previous(&mutable, &mut hasher);
            hasher.finish()
        });
        time("raw walk, mutable rows", &|| {
            lua_value_fingerprint(&lua, &mutable).unwrap()
        });
        time("raw walk, new list of frozen rows", &|| {
            let list: LuaValue = fresh_list.call(frozen.clone()).unwrap();
            lua_value_fingerprint(&lua, &list).unwrap()
        });
        time("new list of frozen rows, list only", &|| {
            let list: LuaValue = fresh_list.call(frozen.clone()).unwrap();
            list.to_pointer() as u64
        });
    }

    #[test]
    #[ignore = "release-only Luau translation workload"]
    fn settings_translation_hit_workload() {
        const MODULE: &str = "@mesh/settings";
        const LABELS: usize = 160;
        const BATCHES: usize = 1_500;
        let catalog: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../../modules/frontend/settings/config/i18n/sk.json"
        )))
        .unwrap();
        let mut locale = LocaleEngine::new("sk");
        locale.load_module_catalog(MODULE, compile_catalog("sk", &catalog));
        let translator = locale.module_translator(MODULE);
        let cell = Arc::new(Mutex::new(LocaleCell {
            resolver: Arc::new(translator.owned()),
        }));
        let lua = Lua::new();
        let keys: Vec<_> = catalog
            .as_object()
            .unwrap()
            .keys()
            .take(LABELS)
            .map(String::as_str)
            .collect();
        let labels = lua.create_sequence_from(keys.iter().copied()).unwrap();
        assert_eq!(labels.raw_len(), LABELS);
        let misses = Arc::new(Mutex::new(Vec::new()));
        let current: Function = create_i18n_library(&lua, cell.clone(), misses.clone())
            .unwrap()
            .get("t")
            .unwrap();
        let previous = lua
            .create_function(move |_, (key, _): (LuaValue, Option<Table>)| {
                let key = match key {
                    LuaValue::String(value) => value.to_str()?.to_string(),
                    other => lua_value_to_string(other),
                };
                let resolution =
                    cell.lock()
                        .unwrap()
                        .resolver
                        .resolve_with(&key, &HashMap::new(), None);
                assert!(!resolution.missing);
                Ok(resolution.text)
            })
            .unwrap();
        let run = lua
            .load(
                "local t, labels, batches = ...\n\
                 local checksum = 0\n\
                 for _ = 1, batches do\n\
                     for _, key in ipairs(labels) do checksum += #t(key) end\n\
                 end\n\
                 return checksum",
            )
            .into_function()
            .unwrap();
        let luau = |translate: &Function| {
            run.call::<usize>((translate.clone(), labels.clone(), BATCHES))
                .unwrap()
        };
        eprintln!("{BATCHES} batches of {LABELS} Settings labels");
        compare_translation_paths(
            "luau_translation_hit_speedup",
            // Crossing into and out of the VM is most of this lane and costs
            // both sides the same, so the ratio depends on the CPU.
            1.0,
            [&|| luau(&previous), &|| luau(&current)],
        );
        assert!(misses.lock().unwrap().is_empty());

        let state = ScriptState::new();
        let bound = LocaleBoundState::new(&state, translator.clone());
        let template = |translate: &dyn Fn(&str) -> String| {
            let mut checksum = 0;
            for _ in 0..BATCHES {
                for key in &keys {
                    checksum += translate(black_box(*key)).len();
                }
            }
            checksum
        };
        compare_translation_paths(
            "template_translation_hit_speedup",
            1.25,
            [
                &|| template(&|key| translator.resolve(key, None).text),
                &|| template(&|key| bound.translate(key).unwrap()),
            ],
        );
    }

    fn compare_translation_paths(
        metric: &str,
        minimum: f64,
        lanes: [&dyn Fn() -> usize; 2],
    ) {
        let mut samples = [Vec::new(), Vec::new()];
        let mut expected = None;
        for pair in 0..6 {
            for lane in [pair % 2, 1 - pair % 2] {
                let started = Instant::now();
                let checksum = lanes[lane]();
                let elapsed = started.elapsed();
                assert_eq!(checksum, *expected.get_or_insert(checksum));
                if pair > 0 {
                    samples[lane].push(elapsed);
                }
            }
        }
        for sample in &mut samples {
            sample.sort_unstable();
        }
        let [previous, current] = samples;
        let speedup = previous[2].as_secs_f64() / current[2].as_secs_f64();
        eprintln!("{metric}: prior {previous:?}; current {current:?}");
        println!("MESH_PERF metric={metric} value={speedup:.6}");
        assert!(
            speedup >= minimum,
            "{metric} was {speedup:.2}x, minimum {minimum}x"
        );
    }
}

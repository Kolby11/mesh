use crate::policy::RuntimePolicy;
use mesh_core_runtime::SandboxConfig;
use mlua::Lua;

/// Shared frontend realms host every loaded UI module (and both profiles
/// during a profile switch), so the VM-wide ceiling is sized above a single
/// module's `SandboxConfig::default().memory_limit`.
const SHARED_REALM_MEMORY_LIMIT: u64 = 256 * 1024 * 1024;

#[derive(Clone)]
struct ThreadRealm {
    lua: Lua,
    policy: RuntimePolicy,
}

fn new_sandboxed_realm() -> ThreadRealm {
    let lua = Lua::new();
    let policy = RuntimePolicy::new(SandboxConfig {
        memory_limit: SHARED_REALM_MEMORY_LIMIT,
        ..SandboxConfig::default()
    });
    policy.install(&lua).expect("sandbox policy init failed");
    ThreadRealm { lua, policy }
}

thread_local! {
    /// One sandboxed Luau realm per execution thread. ScriptContext `_ENV`
    /// tables are the isolation boundary; cloning this handle does not create
    /// another VM or duplicate the standard-library heap.
    static THREAD_REALM: ThreadRealm = new_sandboxed_realm();
}

/// Return a cheap handle to this thread's shared sandboxed Luau realm.
pub fn thread_vm() -> Lua {
    THREAD_REALM.with(|realm| realm.lua.clone())
}

/// Release what retired contexts left in this thread's shared realm: registry
/// slots of dropped keys, which otherwise pin closures until reused, and the
/// garbage a quiet realm would hold until its next collection cycle. Blocks for
/// full collections, so call it only while the thread is idle. Returns the
/// bytes released.
pub fn release_unreferenced_realm_memory() -> usize {
    let lua = thread_vm();
    let before = lua.used_memory();
    collect_realm(&lua);
    before.saturating_sub(lua.used_memory())
}

pub(crate) fn collect_realm(lua: &Lua) {
    // Collecting a host object can drop registry keys it owned.
    for _ in 0..2 {
        lua.expire_registry_values();
        if let Err(error) = lua.gc_collect() {
            tracing::debug!("could not collect a Luau realm: {error}");
            break;
        }
    }
}

/// Return the global backstop policy for this thread's shared realm.
/// Individual [`crate::ScriptContext`] instances derive independent per-context
/// budgets from it so one component's counters do not starve unrelated ones.
pub(crate) fn thread_policy() -> RuntimePolicy {
    THREAD_REALM.with(|realm| realm.policy.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_vm_reuses_one_realm_per_thread() {
        let first = thread_vm();
        let second = thread_vm();
        assert_eq!(
            first.globals().to_pointer(),
            second.globals().to_pointer(),
            "same-thread handles must share one Lua realm"
        );

        let current_identity = first.globals().to_pointer() as usize;
        let other_identity = std::thread::spawn(|| thread_vm().globals().to_pointer() as usize)
            .join()
            .unwrap();
        assert_ne!(
            current_identity, other_identity,
            "different threads must own different Lua realms"
        );
    }

    #[test]
    fn realm_release_frees_values_of_dropped_registry_keys() {
        let lua = thread_vm();
        let kept = lua.create_registry_value(lua.create_table().unwrap()).unwrap();
        let weak = lua.create_table().unwrap();
        let mode = lua.create_table().unwrap();
        mode.set("__mode", "v").unwrap();
        weak.set_metatable(Some(mode)).unwrap();
        let value = lua.create_table().unwrap();
        weak.set("value", &value).unwrap();
        let key = lua.create_registry_value(value).unwrap();
        release_unreferenced_realm_memory();
        assert!(weak.get::<Option<mlua::Table>>("value").unwrap().is_some());

        drop(key);
        lua.gc_collect().unwrap();
        assert!(
            weak.get::<Option<mlua::Table>>("value").unwrap().is_some(),
            "a dropped key alone leaves its value reachable"
        );
        release_unreferenced_realm_memory();
        assert!(weak.get::<Option<mlua::Table>>("value").unwrap().is_none());
        assert!(lua.registry_value::<mlua::Table>(&kept).is_ok());
    }

    #[test]
    fn thread_vm_keeps_standard_libraries_read_only() {
        let lua = thread_vm();
        let result = lua.load("string.format = function() end").exec();
        assert!(result.is_err(), "sandbox should prevent mutating stdlib");
    }

    #[test]
    fn thread_policy_derives_independent_per_context_budgets() {
        let realm = thread_policy();
        let first = realm.new_context_budget();
        let second = realm.new_context_budget();

        assert!(!first.same_counters(&second));
        assert!(!first.same_counters(&realm.budget()));
        assert!(first.heap_limit() < realm.budget().heap_limit());
        assert!(realm.budget().heap_limit() > SandboxConfig::default().memory_limit);
    }
}

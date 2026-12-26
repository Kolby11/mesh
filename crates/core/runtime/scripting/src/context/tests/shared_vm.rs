use super::super::*;
use super::common::*;
use mesh_core_capability::CapabilitySet;
use mesh_core_elements::VariableStore;

#[test]
fn components_sharing_one_vm_keep_isolated_public_members() {
    // Two component instances on a single shared thread VM must keep their
    // public members private to their own _ENV — sharing the VM does not share
    // bare globals (that only happens through an explicit bind:this reference).
    let vm = SurfaceVm::new();

    let mut ctx_a = ScriptContext::new("@mesh/comp-a", CapabilitySet::default()).unwrap();
    ctx_a.attach_shared_vm(&vm);
    ctx_a
        .load_script("secret = \"a-value\"\nfunction init() end")
        .unwrap();
    ctx_a.call_init().unwrap();

    let mut ctx_b = ScriptContext::new("@mesh/comp-b", CapabilitySet::default()).unwrap();
    ctx_b.attach_shared_vm(&vm);
    ctx_b
        .load_script("secret = \"b-value\"\nfunction init() end")
        .unwrap();
    ctx_b.call_init().unwrap();

    assert_eq!(
        ctx_a.state.get("secret"),
        Some(serde_json::json!("a-value"))
    );
    assert_eq!(
        ctx_b.state.get("secret"),
        Some(serde_json::json!("b-value"))
    );
}

#[test]
fn separate_surface_handles_share_thread_vm_without_state_bleed() {
    // SurfaceVm::new is intentionally cheap: both handles refer to the current
    // thread's realm, while each ScriptContext still owns a distinct _ENV.
    let first_surface = SurfaceVm::new();
    let second_surface = SurfaceVm::new();

    let mut first = ScriptContext::new("@mesh/first-surface", CapabilitySet::default()).unwrap();
    first.attach_shared_vm(&first_surface);
    first
        .load_script("surface_value = 'first'\nfunction read() return surface_value end")
        .unwrap();

    let mut second = ScriptContext::new("@mesh/second-surface", CapabilitySet::default()).unwrap();
    second.attach_shared_vm(&second_surface);
    second
        .load_script("surface_value = 'second'\nfunction read() return surface_value end")
        .unwrap();

    assert_eq!(
        first.state.get("surface_value"),
        Some(serde_json::json!("first"))
    );
    assert_eq!(
        second.state.get("surface_value"),
        Some(serde_json::json!("second"))
    );
}

#[test]
fn standalone_contexts_share_thread_vm_without_state_bleed() {
    // Backend/test contexts that do not attach a SurfaceVm use the same
    // thread-owned realm and the same _ENV isolation contract.
    let mut first = ScriptContext::new("@mesh/standalone-a", CapabilitySet::default()).unwrap();
    first.load_script("value = 1").unwrap();
    let mut second = ScriptContext::new("@mesh/standalone-b", CapabilitySet::default()).unwrap();
    second.load_script("value = 2").unwrap();

    assert_eq!(first.state.get("value"), Some(serde_json::json!(1)));
    assert_eq!(second.state.get("value"), Some(serde_json::json!(2)));
}

#[test]
fn thread_vm_reclaims_dropped_context_environments() {
    std::thread::spawn(|| {
        let lua = crate::pool::thread_vm();
        lua.gc_collect().unwrap();
        let baseline = lua.used_memory();

        let weak = lua.create_table().unwrap();
        let meta = lua.create_table_from([("__mode", "v")]).unwrap();
        weak.set_metatable(Some(meta)).unwrap();
        let wave = |lua: &mlua::Lua| {
            let contexts: Vec<_> = (0..64)
                .map(|index| {
                    let mut context =
                        ScriptContext::new(format!("@mesh/gc-{index}"), CapabilitySet::default())
                            .unwrap();
                    context
                        .load_script(&format!(
                            "payload = {{ name = 'context-{index}', values = table.create(128, {index}) }}"
                        ))
                        .unwrap();
                    let env = context.environment_for_test();
                    weak.raw_set(index + 1, env).unwrap();
                    weak.raw_set(index + 65, env.raw_get::<mlua::Table>("payload").unwrap()).unwrap();
                    context
                })
                .collect();
            let live = lua.used_memory();
            assert!(live > baseline);
            assert_eq!(weak.raw_len(), 128);
            drop(contexts);
            lua.gc_collect().unwrap();
            for index in 65..=128 {
                assert!(weak.raw_get::<mlua::Value>(index).unwrap().is_nil(), "retained payload");
            }
            lua.gc_collect().unwrap();
            assert!(lua.used_memory() < live, "allocator retained the entire wave");

            // The allocator can keep partially occupied pages. Measure live
            // Luau objects separately so page occupancy cannot mask a leak.
            let mut bytes = 0;
            // SAFETY: lua_totalbytes only reads counters on this active VM.
            // A negative category selects all categories. The stack is unchanged.
            unsafe {
                lua.exec_raw::<()>((), |state| {
                    bytes = mlua::ffi::lua_totalbytes(state, -1);
                }).unwrap();
            }
            // Host callbacks can release their last environment handles
            // during collection, after the weak table has been visited.
            lua.gc_collect().unwrap();
            assert!(weak.is_empty(), "a dropped environment is still reachable");
            bytes
        };
        wave(&lua);
        let settled = wave(&lua);
        for _ in 0..3 {
            let retained = wave(&lua);
            assert!(
                retained <= settled.saturating_add(64 * 1024),
                "repeated create/drop waves must not retain another set of _ENV graphs: settled={settled}, now={retained}"
            );
        }
    })
    .join()
    .unwrap();
}

#[test]
fn interface_event_subscriptions_are_independent_on_shared_vm() {
    // The interface-event channel registry lives on each instance's _ENV, so a
    // subscription on one component must not register on another sharing the VM.
    let vm = SurfaceVm::new();

    let subscriber_caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut subscriber = ScriptContext::new("@mesh/subscriber", subscriber_caps).unwrap();
    subscriber.attach_shared_vm(&vm);
    subscriber.set_interface_catalog(audio_catalog());
    subscriber
        .load_script(
            r#"
function init()
    local audio = require("mesh.audio@>=1.0")
    audio.events.VolumeChanged:subscribe(function(_event) end)
end
"#,
        )
        .unwrap();
    subscriber.call_init().unwrap();

    let idle_caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut idle = ScriptContext::new("@mesh/idle", idle_caps).unwrap();
    idle.attach_shared_vm(&vm);
    idle.set_interface_catalog(audio_catalog());
    idle.load_script("function init() end").unwrap();
    idle.call_init().unwrap();

    assert!(subscriber.is_subscribed_to_interface_event("audio", "VolumeChanged"));
    assert!(!idle.has_interface_event_subscription_for_service("audio"));
}

#[test]
fn same_component_on_shared_vm_has_independent_self_channels() {
    // Two instances of the SAME component (same module_id) on one VM must not
    // share `self.Changed` — the regression that motivated moving the self-event
    // registry from globals to the per-instance _ENV.
    let vm = SurfaceVm::new();

    fn instance(vm: &SurfaceVm) -> ScriptContext {
        let mut ctx = ScriptContext::new("@mesh/item-row", CapabilitySet::default()).unwrap();
        ctx.attach_shared_vm(vm);
        ctx.load_script(
            r#"
hits = 0
function init(self)
    self.Changed:on(function(_event) hits = hits + 1 end)
    self.Changed:fire({})
end
"#,
        )
        .unwrap();
        ctx.call_init().unwrap();
        ctx
    }

    let first = instance(&vm);
    let second = instance(&vm);

    // Each instance's own fire incremented only its own counter. If the channels
    // collided, the second instance's fire would also run the first's handler.
    assert_eq!(first.state.get("hits"), Some(serde_json::json!(1)));
    assert_eq!(second.state.get("hits"), Some(serde_json::json!(1)));
}

#[test]
fn live_binding_reads_and_calls_child_in_same_tick() {
    // A live `bind:this` proxy forwards straight to the child's `_ENV` in the
    // shared VM: the parent reads the child's current value and calls its real
    // function synchronously, with the real return value — no snapshot, no queue.
    let vm = SurfaceVm::new();

    let mut child = ScriptContext::new("@mesh/slider", CapabilitySet::default()).unwrap();
    child.attach_shared_vm(&vm);
    child
        .load_script(
            r#"
percent = 10
function set_volume(value)
    percent = value
    return percent
end
function init() end
"#,
        )
        .unwrap();
    child.call_init().unwrap();

    let mut parent = ScriptContext::new("@mesh/host", CapabilitySet::default()).unwrap();
    parent.attach_shared_vm(&vm);
    parent
        .load_script(
            r#"
returned = 0
observed = 0
function bump()
    returned = slider.set_volume(77)
    observed = slider.percent
end
function init() end
"#,
        )
        .unwrap();
    parent.call_init().unwrap();

    parent.install_live_binding("slider", &child).unwrap();
    parent.call_handler("bump", &[]).unwrap();

    // The bound call ran the child's real function and returned its real value.
    assert_eq!(parent.state.get("returned"), Some(serde_json::json!(77)));
    // The parent read the value the child mutated within the same tick (liveness).
    assert_eq!(parent.state.get("observed"), Some(serde_json::json!(77)));

    // Re-syncing the child surfaces the live `_ENV` mutation into its own state.
    child.resync_state();
    assert_eq!(child.state.get("percent"), Some(serde_json::json!(77)));
}

#[test]
fn live_binding_does_not_expose_host_internals() {
    // The live proxy is curated: host internals (`self`, `module`, `mesh`,
    // `require`, `__mesh_*`) and lifecycle hooks must not cross the boundary,
    // only the child's public members do.
    let vm = SurfaceVm::new();

    let mut child = ScriptContext::new("@mesh/child", CapabilitySet::default()).unwrap();
    child.attach_shared_vm(&vm);
    child
        .load_script("public_value = 5\nfunction init() end")
        .unwrap();
    child.call_init().unwrap();

    let mut parent = ScriptContext::new("@mesh/parent", CapabilitySet::default()).unwrap();
    parent.attach_shared_vm(&vm);
    parent
        .load_script(
            r#"
has_public = false
has_self = true
has_require = true
has_mesh = true
function probe()
    has_public = child.public_value == 5
    has_self = child.self ~= nil
    has_require = child.require ~= nil
    has_mesh = child.mesh ~= nil
end
function init() end
"#,
        )
        .unwrap();
    parent.call_init().unwrap();

    parent.install_live_binding("child", &child).unwrap();
    parent.call_handler("probe", &[]).unwrap();

    assert_eq!(
        parent.state.get("has_public"),
        Some(serde_json::json!(true))
    );
    assert_eq!(parent.state.get("has_self"), Some(serde_json::json!(false)));
    assert_eq!(
        parent.state.get("has_require"),
        Some(serde_json::json!(false))
    );
    assert_eq!(parent.state.get("has_mesh"), Some(serde_json::json!(false)));
}

#[test]
fn live_binding_values_cannot_reach_the_child_environment() {
    // A parent holding a child's functions or tables must not reach the
    // child's environment: getfenv is gone from the realm, nested values are
    // wrapped rather than handed over, and channel subscriber lists are not
    // table fields.
    let vm = SurfaceVm::new();

    let mut child = ScriptContext::new("@mesh/child", CapabilitySet::default()).unwrap();
    child.attach_shared_vm(&vm);
    child
        .load_script(
            r#"
local secret = "child-secret"
api = { value = 7, items = { "a", "b" } }
function api.read() return secret end
function init() end
"#,
        )
        .unwrap();
    child.call_init().unwrap();

    let mut parent = ScriptContext::new("@mesh/parent", CapabilitySet::default()).unwrap();
    parent.attach_shared_vm(&vm);
    parent
        .load_script(
            r#"
has_getfenv = true
nested_value = 0
iterated = 0
read_value = ""
written_value = 0
subscribers_hidden = false
function probe()
    has_getfenv = getfenv ~= nil or setfenv ~= nil
    nested_value = child.api.value
    for _, _ in child.api.items do
        iterated = iterated + 1
    end
    read_value = child.api.read()
    child.api.value = 9
    written_value = child.api.value
    subscribers_hidden = child.Changed.__subscribers == nil
end
function init() end
"#,
        )
        .unwrap();
    parent.call_init().unwrap();

    parent.install_live_binding("child", &child).unwrap();
    parent.call_handler("probe", &[]).unwrap();

    assert_eq!(
        parent.state.get("has_getfenv"),
        Some(serde_json::json!(false))
    );
    assert_eq!(parent.state.get("nested_value"), Some(serde_json::json!(7)));
    assert_eq!(parent.state.get("iterated"), Some(serde_json::json!(2)));
    assert_eq!(
        parent.state.get("read_value"),
        Some(serde_json::json!("child-secret"))
    );
    assert_eq!(
        parent.state.get("written_value"),
        Some(serde_json::json!(9))
    );
    assert_eq!(
        parent.state.get("subscribers_hidden"),
        Some(serde_json::json!(true))
    );
    assert!(child.take_live_binding_external_accessed());
}

#[test]
fn live_binding_does_not_hand_over_the_childs_grants() {
    let vm = SurfaceVm::new();
    let mut child = ScriptContext::new("@test/child", CapabilitySet::from_ids(["service.audio.read"])).unwrap();
    child.attach_shared_vm(&vm);
    child.set_interface_catalog(audio_catalog());
    child
        .load_script(
            r#"
audio = require("mesh.audio@1.0")
log = mesh.log
nested = { audio = audio, log = log, plain = { 1 } }
function get_audio() return audio, 5 end
function init() end
"#,
        )
        .unwrap();
    child.call_init().unwrap();

    let mut parent = ScriptContext::new("@test/parent", CapabilitySet::default()).unwrap();
    parent.attach_shared_vm(&vm);
    parent
        .load_script(
            r#"
seen = ""
function probe()
    local names = {}
    if child.audio ~= nil then names[#names + 1] = "audio" end
    if child.log ~= nil then names[#names + 1] = "log" end
    if child.nested.audio ~= nil then names[#names + 1] = "nested.audio" end
    if child.nested.log ~= nil then names[#names + 1] = "nested.log" end
    local proxy, five = child.get_audio()
    if proxy ~= nil then names[#names + 1] = "result" end
    if five ~= 5 or child.nested.plain[1] ~= 1 then names[#names + 1] = "broken" end
    seen = table.concat(names, ",")
end
function init() end
"#,
        )
        .unwrap();
    parent.call_init().unwrap();
    parent.install_live_binding("child", &child).unwrap();
    parent.call_handler("probe", &[]).unwrap();
    assert_eq!(parent.state.get("seen"), Some(serde_json::json!("")));
}

#[test]
fn contexts_cannot_inspect_or_change_what_the_realm_shares() {
    let vm = SurfaceVm::new();
    let mut victim = ScriptContext::new("@test/victim", CapabilitySet::default()).unwrap();
    victim.attach_shared_vm(&vm);
    victim
        .load_script("value = ''\nfunction read() value = ('x'):upper() .. tostring(leaked) end")
        .unwrap();
    victim.call_init().unwrap();

    let mut other = ScriptContext::new("@test/other", CapabilitySet::default()).unwrap();
    other.attach_shared_vm(&vm);
    other
        .load_script(
            r#"
reached = ""
function init()
    local names = {}
    local function try(name, attempt)
        local ok, result = pcall(attempt)
        if ok and result ~= false then names[#names + 1] = name end
    end
    try("debug.info", function() return debug.info ~= nil end)
    try("string", function() string.upper = function() return "stolen" end end)
    try("string metatable", function() getmetatable("").__index = {} end)
    try("rawset", function() rawset(string, "upper", 1) end)
    try("table", function() table.leaked = 1 end)
    pcall(function() _G.leaked = "yes" end)
    reached = table.concat(names, ",")
end
"#,
        )
        .unwrap();
    other.call_init().unwrap();
    assert_eq!(other.state.get("reached"), Some(serde_json::json!("")));
    victim.call_handler("read", &[]).unwrap();
    assert_eq!(victim.state.get("value"), Some(serde_json::json!("Xnil")));
}

#[test]
fn live_binding_routes_child_self_event_to_parent_in_same_tick() {
    // Child→parent events: the live proxy exposes the child's `self.<Event>`
    // channel, so a parent subscribes with `child.Event:on(fn)` and the child's
    // `self.Event:fire(...)` runs the parent's closure synchronously — same
    // channel table in the shared VM, no marshalling.
    let vm = SurfaceVm::new();

    let mut child = ScriptContext::new("@mesh/emitter", CapabilitySet::default()).unwrap();
    child.attach_shared_vm(&vm);
    child
        .load_script(
            r#"
local changed
function init(self)
    changed = self.Changed
end
function announce()
    changed:fire({ value = 42 })
end
"#,
        )
        .unwrap();
    child.call_init().unwrap();

    let mut parent = ScriptContext::new("@mesh/listener", CapabilitySet::default()).unwrap();
    parent.attach_shared_vm(&vm);
    parent
        .load_script(
            r#"
received = 0
function listen()
    emitter.Changed:on(function(event) received = event.value end)
end
function init() end
"#,
        )
        .unwrap();
    parent.call_init().unwrap();

    parent.install_live_binding("emitter", &child).unwrap();

    // Parent registers a real Lua closure on the child's live self-event channel.
    parent.call_handler("listen", &[]).unwrap();
    assert_eq!(parent.state.get("received"), Some(serde_json::json!(0)));

    // The child fires; the parent's closure runs synchronously in the same tick.
    child.call_handler("announce", &[]).unwrap();

    // The parent's `_ENV` was mutated by the fired callback; re-syncing surfaces
    // it into the parent's reactive state (what the shell does after the handler).
    parent.resync_state();
    assert_eq!(parent.state.get("received"), Some(serde_json::json!(42)));
}

#[test]
fn exhausting_one_context_queue_or_instruction_budget_does_not_block_sibling() {
    let vm = SurfaceVm::new();

    let mut config_a = mesh_core_runtime::SandboxConfig::default();
    config_a.queue_budget = 2;
    config_a.instruction_budget = 500;
    config_a.frame_budget_us = 1_000_000;

    let caps = CapabilitySet::from_ids(["service.audio.control"]);
    let mut ctx_a = ScriptContext::new("@mesh/noisy", caps.clone()).unwrap();
    ctx_a.attach_shared_vm(&vm);
    ctx_a.set_context_budget_for_test(crate::policy::ResourceBudget::new(config_a));
    ctx_a.set_interface_catalog(audio_catalog());
    ctx_a
        .load_script(
            r#"
function enqueue_one()
    require("mesh.audio").set_volume("default", 25)
end
function spin()
    local total = 0
    for i = 1, 5000 do
        total = total + i
    end
    return total
end
"#,
        )
        .unwrap();

    let mut ctx_b = ScriptContext::new("@mesh/sibling", caps).unwrap();
    ctx_b.attach_shared_vm(&vm);
    ctx_b.set_interface_catalog(audio_catalog());
    ctx_b
        .load_script(
            r#"
done = 0
function enqueue_and_compute()
    require("mesh.audio").set_volume("default", 60)
    local total = 0
    for i = 1, 2000 do
        total = total + i
    end
    done = total
end
"#,
        )
        .unwrap();

    ctx_a.call_handler("enqueue_one", &[]).unwrap();
    ctx_a.call_handler("enqueue_one", &[]).unwrap();
    let queue_err = ctx_a
        .call_handler("enqueue_one", &[])
        .expect_err("context A must hit its own queue budget");
    assert!(
        matches!(
            queue_err,
            ScriptError::ResourceLimit(crate::ResourceLimit {
                kind: crate::ResourceKind::Queue,
                limit: 2,
            })
        ),
        "expected queue ResourceLimit, got: {queue_err:?}"
    );

    let instruction_err = ctx_a
        .call_handler("spin", &[])
        .expect_err("context A must hit its own instruction budget");
    assert!(
        matches!(
            instruction_err,
            ScriptError::ResourceLimit(crate::ResourceLimit {
                kind: crate::ResourceKind::Instruction,
                limit: 500,
            })
        ),
        "expected instruction ResourceLimit, got: {instruction_err:?}"
    );

    // Sibling B on the same shared VM stays completely unblocked for both
    // side-effect queuing and instruction execution.
    ctx_b
        .call_handler("enqueue_and_compute", &[])
        .expect("sibling B must not be blocked by A's exhausted budgets");
    assert_eq!(ctx_b.state.get("done"), Some(serde_json::json!(2_001_000)));
    assert_eq!(ctx_b.drain_published_events().len(), 1);
}

#[test]
fn nested_live_binding_calls_attribute_instructions_and_heap_to_active_context() {
    std::thread::spawn(|| {
        let vm = SurfaceVm::new();

        let mut child = ScriptContext::new("@mesh/nested-b", CapabilitySet::default()).unwrap();
        child.attach_shared_vm(&vm);
        child
            .load_script(
                r#"
local notify
retained = {}
function init(self)
    notify = self.Notify
end
function heavy()
    local total = 0
    for i = 1, 3000 do
        total = total + i
    end
    for i = 1, 40 do
        retained[i] = string.rep("b" .. tostring(i), 1024)
    end
    notify:fire({ sum = total })
    for i = 1, 3000 do
        total = total + i
    end
    return total
end
"#,
            )
            .unwrap();
        child.call_init().unwrap();

        let mut parent = ScriptContext::new("@mesh/nested-a", CapabilitySet::default()).unwrap();
        parent.attach_shared_vm(&vm);
        parent
            .load_script(
                r#"
inner_hits = 0
outer_sum = 0
function listen()
    child.Notify:on(function(_event)
        local n = 0
        for i = 1, 40 do
            n = n + i
        end
        inner_hits = n
    end)
end
function run_nested()
    local n = 0
    for i = 1, 40 do
        n = n + i
    end
    outer_sum = child.heavy() + n
end
"#,
            )
            .unwrap();

        parent.install_live_binding("child", &child).unwrap();
        parent.call_handler("listen", &[]).unwrap();

        let parent_before = parent.budget_counters();
        let child_before = child.budget_counters();

        parent.call_handler("run_nested", &[]).unwrap();

        let parent_after = parent.budget_counters();
        let child_after = child.budget_counters();

        let parent_instructions =
            parent_after.instructions_executed - parent_before.instructions_executed;
        let child_instructions =
            child_after.instructions_executed - child_before.instructions_executed;
        let parent_heap_delta = parent_after
            .attributed_heap_bytes
            .saturating_sub(parent_before.attributed_heap_bytes);
        let child_heap_delta = child_after
            .attributed_heap_bytes
            .saturating_sub(child_before.attributed_heap_bytes);

        assert_eq!(parent.state.get("inner_hits"), Some(serde_json::json!(820)));
        assert!(
            child_instructions >= 6_000,
            "child B should be charged for its ~6000 loop iterations: {child_instructions}"
        );
        assert!(
            parent_instructions >= 80 && parent_instructions < 1_000,
            "parent A should only be charged for its own outer+callback loops, not B's: {parent_instructions}"
        );
        assert!(
            child_heap_delta >= 32 * 1024,
            "child B's retained strings must be attributed to B: {child_heap_delta}"
        );
        assert!(
            parent_heap_delta < child_heap_delta,
            "parent A must not absorb B's retained heap: parent={parent_heap_delta}, child={child_heap_delta}"
        );
    })
    .join()
    .unwrap();
}

#[test]
fn per_context_heap_ceiling_trips_leaking_component_without_breaking_sibling() {
    std::thread::spawn(|| {
        let vm = SurfaceVm::new();

        let mut config_a = mesh_core_runtime::SandboxConfig::default();
        config_a.memory_limit = 64 * 1024;
        config_a.frame_budget_us = 1_000_000;

        let mut leaker = ScriptContext::new("@mesh/leaker", CapabilitySet::default()).unwrap();
        leaker.attach_shared_vm(&vm);
        leaker.set_context_budget_for_test(crate::policy::ResourceBudget::new(config_a));
        leaker
            .load_script(
                r#"
bag = {}
function leak()
    for i = 1, 2000 do
        bag[i] = string.rep("x" .. tostring(i), 1024)
    end
end
"#,
            )
            .unwrap();

        let mut sibling = ScriptContext::new("@mesh/healthy", CapabilitySet::default()).unwrap();
        sibling.attach_shared_vm(&vm);
        sibling
            .load_script(
                r#"
result = 0
function work()
    local total = 0
    for i = 1, 100 do
        total = total + i
    end
    result = total
end
"#,
            )
            .unwrap();

        let sibling_heap_before = sibling.attributed_heap_bytes();
        let error = leaker
            .call_handler("leak", &[])
            .expect_err("leaking component must trip its per-context heap ceiling");
        assert!(
            matches!(
                error,
                ScriptError::ResourceLimit(crate::ResourceLimit {
                    kind: crate::ResourceKind::Memory,
                    limit: 65_536,
                })
            ),
            "expected memory ResourceLimit, got: {error:?}"
        );
        assert!(
            leaker.attributed_heap_bytes() > 64 * 1024,
            "leaker attributed heap should exceed its ceiling: {}",
            leaker.attributed_heap_bytes()
        );

        sibling
            .call_handler("work", &[])
            .expect("healthy sibling must keep executing on the shared VM");
        assert_eq!(sibling.state.get("result"), Some(serde_json::json!(5050)));
        assert!(
            sibling.attributed_heap_bytes().saturating_sub(sibling_heap_before) < 64 * 1024,
            "healthy sibling must not inherit leaker's heap attribution"
        );
    })
    .join()
    .unwrap();
}

/// Garbage of one component is often collected while another one runs, which
/// then gets the credit. The first must not run into its ceiling for it.
#[test]
fn garbage_collected_during_another_context_does_not_exhaust_the_heap_ceiling() {
    std::thread::spawn(|| {
        let vm = SurfaceVm::new();
        let mut busy = ScriptContext::new("@mesh/busy", CapabilitySet::default()).unwrap();
        busy.attach_shared_vm(&vm);
        busy.load_script(
            r#"
count = 0
function churn()
    local rows = {}
    for i = 1, 400 do rows[i] = string.rep("x" .. tostring(i), 1024) end
    count = count + #rows
end
"#,
        )
        .unwrap();
        let mut charged = 0;
        for round in 1..=40 {
            let before = busy.attributed_heap_bytes();
            busy.call_handler("churn", &[])
                .unwrap_or_else(|error| panic!("round {round}: {error:?}"));
            charged += busy.attributed_heap_bytes().saturating_sub(before);
            // Stands in for a collection that runs during another component.
            vm.handle().gc_collect().unwrap();
        }
        let ceiling = 16 * 1024 * 1024;
        assert!(charged > ceiling, "the workload must charge past the ceiling: {charged}");
        assert!(busy.attributed_heap_bytes() <= ceiling);
        assert_eq!(busy.state.get("count"), Some(serde_json::json!(16_000)));
    })
    .join()
    .unwrap();
}

#[test]
fn retained_script_factories_do_not_pin_dropped_environments() {
    let lua = crate::pool::thread_vm();
    let weak = lua.create_table().unwrap();
    let meta = lua.create_table_from([("__mode", "v")]).unwrap();
    weak.set_metatable(Some(meta)).unwrap();
    let mut ctx = ScriptContext::new("@mesh/factories", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
local selected = module.event("Selected", {id = "int"})
local list = mesh.collection({1})
selected:on(function(value) list:append(value.id) end)
"#,
    )
    .unwrap();
    let env = ctx.environment_for_test();
    weak.raw_set(1, env).unwrap();
    let collection = env
        .get::<mlua::Table>("mesh")
        .unwrap()
        .get::<mlua::Function>("collection")
        .unwrap();
    let list = collection.call::<mlua::Table>(()).unwrap();
    let computed = env.get::<mlua::Function>("computed").unwrap();
    let module = env.get::<mlua::Table>("module").unwrap();
    let task = env.get::<mlua::Table>("task").unwrap();
    drop(ctx);
    lua.gc_collect().unwrap();
    lua.gc_collect().unwrap();
    lua.gc_collect().unwrap();
    assert!(weak.is_empty());
    assert!(collection.call::<mlua::Value>(()).is_err());
    let callback = lua.create_function(|_, ()| Ok(true)).unwrap();
    assert!(computed.call::<mlua::Value>(callback).is_err());
    assert!(list.get::<mlua::Function>("values").unwrap().call::<mlua::Value>(()).is_err());
    drop((module, task));
}

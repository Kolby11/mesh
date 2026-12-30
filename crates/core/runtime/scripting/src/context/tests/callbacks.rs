use super::super::*;
use mesh_core_capability::CapabilitySet;
use mesh_core_component::{ComponentFile, parse_component};
use mesh_core_elements::{CallbackHandle, HandlerTarget, VariableStore};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

fn context(source: &str) -> (ScriptContext, ComponentFile) {
    let component = parse_component(source).unwrap();
    let mut context =
        ScriptContext::new("@test/function-handlers", CapabilitySet::default()).unwrap();
    context
        .compile_and_execute_component_with_compiled(
            component
                .script
                .as_ref()
                .map_or("", |script| script.source.as_str()),
            &[],
            &component.template_expressions,
        )
        .unwrap();
    (context, component)
}
fn handle(target: HandlerTarget) -> CallbackHandle {
    let HandlerTarget::Function { callback, .. } = target else {
        panic!("not a real function")
    };
    callback
}
fn bind(
    context: &ScriptContext,
    component: &ComponentFile,
    index: usize,
    locals: Map<String, Value>,
) -> HandlerTarget {
    context
        .bind_handler_expression(
            &component.template_expressions[index],
            &locals,
            "test callback",
        )
        .unwrap()
}

#[test]
fn handlers_resolve_private_functions_and_cache_stable_function_values() {
    let (mut context, component) = context(
        r#"
<template><button onclick={private} /></template>
<script lang="luau">
count = 0
local function private(event) count = count + event.amount end
</script>"#,
    );
    let first = handle(bind(&context, &component, 0, Map::new()));
    let second = handle(bind(&context, &component, 0, Map::new()));
    assert_eq!(first, second);
    context
        .call_callback(&first, &[json!({"amount":3})])
        .unwrap();
    assert_eq!(context.state.get("count"), Some(json!(3)));
}

#[test]
fn self_event_channel_forwards_bound_event_and_reuses_callback() {
    let (mut context, component) = context(
        r#"
<template><button onclick={self.Changed} /></template>
<script lang="luau">
received = 0
local changed = self.Changed
changed:on(function(event) received = event.amount end)
</script>"#,
    );
    let first = handle(bind(&context, &component, 0, Map::new()));
    let second = handle(bind(&context, &component, 0, Map::new()));
    assert_eq!(first, second);
    context
        .call_callback(&first, &[json!({"amount": 7})])
        .unwrap();
    assert_eq!(context.state.get("received"), Some(json!(7)));
}

#[test]
fn table_arguments_and_methods_use_real_luau_calls() {
    let (mut context, component) = context(
        r#"
<template><button onclick={actions:pick({ a = 2, b = 3 })} /></template>
<script lang="luau">
count = 0
kind = ""
local actions = { base = 10 }
function actions:pick(value, event) count = self.base + value.a + value.b; kind = event.type end
</script>"#,
    );
    let callback = handle(bind(&context, &component, 0, Map::new()));
    context
        .call_callback(&callback, &[json!({"type":"click"})])
        .unwrap();
    assert_eq!(context.state.get("count"), Some(json!(15)));
    assert_eq!(context.state.get("kind"), Some(json!("click")));
}

#[test]
fn inline_closures_capture_their_rendered_loop_locals() {
    let (mut context, component) = context(
        r#"
<template><button onclick={function() selected = item.id end} /></template>
<script lang="luau">selected = ""</script>"#,
    );
    let first = handle(bind(
        &context,
        &component,
        0,
        Map::from_iter([("item".into(), json!({"id":"first"}))]),
    ));
    let second = handle(bind(
        &context,
        &component,
        0,
        Map::from_iter([("item".into(), json!({"id":"second"}))]),
    ));
    context.call_callback(&first, &[]).unwrap();
    assert_eq!(context.state.get("selected"), Some(json!("first")));
    context.call_callback(&second, &[]).unwrap();
    assert_eq!(context.state.get("selected"), Some(json!("second")));
}

#[test]
fn callbacks_expire_on_reload_and_reject_another_context() {
    let (mut owner, component) = context(
        r#"<template><button onclick={function() count = 1 end} /></template><script lang="luau">count = 0</script>"#,
    );
    let callback = handle(bind(&owner, &component, 0, Map::new()));
    let mut other = ScriptContext::new("@test/other", CapabilitySet::default()).unwrap();
    assert!(other.call_callback(&callback, &[]).is_err());
    owner.load_script("count = 100").unwrap();
    assert!(owner.call_callback(&callback, &[]).is_err());
    assert_eq!(owner.state.get("count"), Some(json!(100)));
}

#[test]
fn callback_props_are_real_functions_available_during_setup_and_restore_defaults() {
    let (mut owner, component) = context(
        r#"<template><button onclick={function() count = count + 1 end} /></template><script lang="luau">count = 0</script>"#,
    );
    let callback = bind(&owner, &component, 0, Map::new());
    let mut child = ScriptContext::new("@test/child", CapabilitySet::default()).unwrap();
    child.set_initial_callback_props(BTreeMap::from([("onActivate".into(), callback)]));
    child
        .load_script(
            r#"
local captured = onActivate
own = 0
function onActivate() own = own + 1 end
function triggerCaptured() captured() end
function triggerCurrent() onActivate() end
"#,
        )
        .unwrap();
    child.call_handler("triggerCaptured", &[]).unwrap();
    child.call_handler("triggerCurrent", &[]).unwrap();
    assert!(owner.take_live_binding_external_accessed());
    owner.resync_state();
    assert_eq!(owner.state.get("count"), Some(json!(2)));
    child.set_callback_props(&BTreeMap::new()).unwrap();
    child.call_handler("triggerCurrent", &[]).unwrap();
    assert_eq!(child.state.get("own"), Some(json!(1)));
    owner.uninit();
    assert!(child.call_handler("triggerCaptured", &[]).is_err());
}

#[test]
fn callback_errors_and_budgets_do_not_poison_later_callbacks() {
    let (mut context, component) = context(
        r#"
<template><button onclick={infinite} /><button onclick={good} /></template>
<script lang="luau">
count = 0
local function infinite() while true do end end
local function good() count = count + 1 end
</script>"#,
    );
    let infinite = handle(bind(&context, &component, 0, Map::new()));
    let good = handle(bind(&context, &component, 1, Map::new()));
    assert!(context.call_callback(&infinite, &[]).is_err());
    context.call_callback(&good, &[]).unwrap();
    assert_eq!(context.state.get("count"), Some(json!(1)));
}

#[test]
fn rebinding_a_function_invalidates_the_handler_without_json_state() {
    let (mut context, component) = context(
        r#"
<template><button onclick={selectedHandler} /></template>
<script lang="luau">
count = 0
local selectedHandler = function() count = 1 end
function swap() selectedHandler = function() count = 2 end end
function noop() end
</script>"#,
    );
    let first = handle(bind(&context, &component, 0, Map::new()));
    context.mark_template_dependencies_ready();
    context.state.clear_dirty();
    context.call_handler("swap", &[]).unwrap();
    assert!(context.state.is_dirty());
    assert!(context.dirty_state_affects_template());
    let second = handle(bind(&context, &component, 0, Map::new()));
    assert_ne!(first, second);
    context.call_callback(&second, &[]).unwrap();
    assert_eq!(context.state.get("count"), Some(json!(2)));
    context.state.clear_dirty();
    context.call_handler("noop", &[]).unwrap();
    assert!(!context.state.is_dirty());
    let _ = context.call_handler("unmount", &[]);
    assert!(context.call_callback(&second, &[]).is_err());
}

fn rows(count: usize) -> Vec<Map<String, Value>> {
    (0..count)
        .map(|id| {
            Map::from_iter([(
                "item".into(),
                json!({"id": id + 1, "name": format!("Item {id}"), "running": id % 2 == 0}),
            )])
        })
        .collect()
}

#[test]
fn reference_handlers_are_resolved_once_for_every_row_that_shares_them() {
    let (mut context, component) = context(
        r#"
<template><button onclick={actions.pick} /></template>
<script lang="luau">
picked = 0
local lookups = 0
local function first() picked = 1 end
local function second() picked = 2 end
local current = first
local actions = setmetatable({}, { __index = function() lookups += 1; return current end })
function count() picked = lookups end
function swap() current = second end
function noop() end
</script>"#,
    );
    let rows = rows(8);
    let bound: Vec<_> = rows
        .iter()
        .map(|row| handle(bind(&context, &component, 0, row.clone())))
        .collect();
    let lookups = |context: &mut ScriptContext| {
        context.call_handler("count", &[]).unwrap();
        context.state.get("picked").unwrap().as_u64().unwrap()
    };
    let before = lookups(&mut context);
    context.call_handler("noop", &[]).unwrap();
    // `count` synchronizes after it records, as `noop` does.
    assert_eq!(lookups(&mut context) - before, 2);

    context.state.clear_dirty();
    context.call_handler("noop", &[]).unwrap();
    assert!(!context.state.is_dirty());
    context.call_handler("swap", &[]).unwrap();
    assert!(context.state.is_dirty());
    for (row, old) in rows.iter().zip(&bound) {
        let new = handle(bind(&context, &component, 0, row.clone()));
        assert_ne!(&new, old);
        context.call_callback(&new, &[]).unwrap();
        assert_eq!(context.state.get("picked"), Some(json!(2)));
    }
}

#[test]
fn reference_handlers_that_read_the_row_are_resolved_for_each_row() {
    let (mut context, component) = context(
        r#"
<template><button onclick={handlers[item.id]} /></template>
<script lang="luau">
local handlers = { function() end, function() end, function() end }
function swap_last() handlers[3] = function() end end
function noop() end
</script>"#,
    );
    assert!(component.template_expressions[0].is_reference());
    let _bound: Vec<_> = rows(3)
        .into_iter()
        .map(|row| handle(bind(&context, &component, 0, row)))
        .collect();
    context.state.clear_dirty();
    context.call_handler("noop", &[]).unwrap();
    assert!(!context.state.is_dirty());
    context.call_handler("swap_last", &[]).unwrap();
    assert!(context.state.is_dirty());
}

#[test]
#[ignore = "release profile for reference handler synchronization"]
fn reference_handler_sync_profile() {
    for count in [1, 40, 200] {
        let (mut context, component) = context(
            r#"
<template><button onclick={pick} /></template>
<script lang="luau">
function pick(event) end
function noop() end
</script>"#,
        );
        let _bound: Vec<_> = rows(count)
            .into_iter()
            .map(|row| handle(bind(&context, &component, 0, row)))
            .collect();
        for _ in 0..5 {
            let started = crate::policy::thread_cpu_us();
            for _ in 0..2_000 {
                context.call_handler("noop", &[]).unwrap();
            }
            let spent = crate::policy::thread_cpu_us() - started;
            println!("{count} rows: {:.2} us per handler", spent as f64 / 2_000.0);
        }
    }
}

#[test]
fn event_calls_are_deferred_and_reuse_their_bound_handle() {
    let (mut owner, component) = context(
        r#"
<template><button onclick={pick({ amount = amount })} /></template>
<script lang="luau">
count = 0
amount = 1
local function pick(value, event) count = value.amount + event.extra end
function change() amount = 10 end
</script>"#,
    );
    let expression = &component.template_expressions[0];
    let first = handle(
        owner
            .bind_event_expression(expression, &Map::new(), "pick", true)
            .unwrap()
            .unwrap(),
    );
    let second = handle(
        owner
            .bind_event_expression(expression, &Map::new(), "pick", true)
            .unwrap()
            .unwrap(),
    );
    assert_eq!(first, second);
    assert_eq!(owner.state.get("count"), Some(json!(0)));
    owner.call_handler("change", &[]).unwrap();
    owner.call_callback(&first, &[json!({"extra": 2})]).unwrap();
    assert_eq!(owner.state.get("count"), Some(json!(12)));
}

#[test]
fn forwarded_callback_functions_keep_the_defining_environment() {
    let (mut owner, component) = context(
        r#"<template><button onclick={function(value) count = count + value end} /></template><script lang="luau">count = 0</script>"#,
    );
    let callback = bind(&owner, &component, 0, Map::new());
    let middle_component =
        parse_component(r#"<template><button onclick={onPick} /></template>"#).unwrap();
    let mut middle = ScriptContext::new("@test/middle", CapabilitySet::default()).unwrap();
    middle.set_initial_callback_props(BTreeMap::from([("onPick".into(), callback)]));
    middle
        .compile_and_execute_component_with_compiled(
            "",
            &[],
            &middle_component.template_expressions,
        )
        .unwrap();
    let forwarded = bind(&middle, &middle_component, 0, Map::new());
    let mut child = ScriptContext::new("@test/last", CapabilitySet::default()).unwrap();
    child.set_initial_callback_props(BTreeMap::from([("onPick".into(), forwarded)]));
    child
        .load_script("function trigger() onPick(7) end")
        .unwrap();
    child.call_handler("trigger", &[]).unwrap();
    owner.resync_state();
    assert_eq!(owner.state.get("count"), Some(json!(7)));
    middle.uninit();
    assert!(child.call_handler("trigger", &[]).is_err());
}

#[test]
fn callback_binding_limit_reclaims_dropped_handles() {
    let (owner, component) =
        context(r#"<template><button onclick={function() return item end} /></template>"#);
    let mut callbacks = Vec::new();
    for item in 0..4096 {
        callbacks.push(bind(
            &owner,
            &component,
            0,
            Map::from_iter([("item".into(), json!(item))]),
        ));
    }
    assert!(
        owner
            .bind_handler_expression(&component.template_expressions[0], &Map::new(), "overflow")
            .is_err()
    );
    callbacks.clear();
    assert!(
        owner
            .bind_handler_expression(&component.template_expressions[0], &Map::new(), "reclaimed")
            .is_ok()
    );
}

#[test]
fn callback_does_not_inherit_the_callers_host_grants() {
    let (mut owner, component) = context(
        r#"
<template><button onclick={function() mesh.shell.show_surface("@test/surface") end} /></template>"#,
    );
    let callback = bind(&owner, &component, 0, Map::new());
    let mut child = ScriptContext::new(
        "@test/privileged-child",
        CapabilitySet::from_ids(["shell.surface"]),
    )
    .unwrap();
    child.set_initial_callback_props(BTreeMap::from([("onPick".into(), callback)]));
    child
        .load_script("function trigger() onPick() end")
        .unwrap();
    let error = child.call_handler("trigger", &[]).unwrap_err();
    assert!(error.to_string().contains("shell.surface"), "{error}");
    assert!(owner.drain_shell_effects().is_empty());
    assert!(child.drain_shell_effects().is_empty());
}

#[test]
fn nil_disables_optional_handlers_and_rebinding_enables_them() {
    let (mut owner, component) = context(
        r#"<template><button onclick={optional} /></template>
<script lang="luau">local optional = nil; count = 0
function enable() optional = function() count = count + 1 end end
</script>"#,
    );
    let expression = &component.template_expressions[0];
    assert!(
        owner
            .bind_event_expression(expression, &Map::new(), "optional", false)
            .unwrap()
            .is_none()
    );
    owner.state.clear_dirty();
    owner.call_handler("enable", &[]).unwrap();
    assert!(owner.state.is_dirty());
    let callback = handle(
        owner
            .bind_event_expression(expression, &Map::new(), "optional", false)
            .unwrap()
            .unwrap(),
    );
    owner.call_callback(&callback, &[]).unwrap();
    assert_eq!(owner.state.get("count"), Some(json!(1)));
}

#[test]
fn value_write_back_callback_notifies_template_readers_and_effects() {
    let (mut context, component) = context(
        r#"
<template><slider value={volume} onchange={function(...) volume = ... end} /></template>
<script lang="luau">
volume = 10
effect(function() observed = volume * 2 end)
</script>"#,
    );
    assert!(context.run_reactive_effects().is_empty());
    let read = component
        .template_expressions
        .iter()
        .find(|expression| expression.source() == "volume")
        .unwrap();
    context
        .evaluate_compiled_template_expression(read, &Map::new())
        .unwrap();
    let setter = component
        .template_expressions
        .iter()
        .find(|expression| expression.source().contains("function"))
        .unwrap();
    let callback = handle(
        context
            .bind_event_expression(setter, &Map::new(), "write-back", true)
            .unwrap()
            .unwrap(),
    );
    context.state.clear_dirty();
    context.call_callback(&callback, &[json!(37.5)]).unwrap();
    assert!(context.state.is_dirty());
    assert!(context.dirty_state_affects_template());
    assert!(context.run_reactive_effects().is_empty());
    assert_eq!(context.state.get("volume"), Some(json!(37.5)));
    assert_eq!(context.state.get("observed"), Some(json!(75)));
    assert_eq!(
        context
            .evaluate_compiled_template_expression(read, &Map::new())
            .unwrap()
            .0,
        json!(37.5)
    );
}

#[test]
#[ignore = "release profile for deferred event bindings"]
fn deferred_list_binding_profile() {
    let (owner, component) = context(
        r#"
<template><button onclick={pick(item.id)} /></template>
<script lang="luau">
local function pick(id) end
</script>"#,
    );
    let expression = &component.template_expressions[0];
    let locals: Vec<_> = (0..40)
        .map(|id| {
            Map::from_iter([(
                "item".into(),
                json!({"id": id, "name": format!("Item {id}")}),
            )])
        })
        .collect();
    let bind = |offset: usize| {
        locals[offset..offset + 20]
            .iter()
            .map(|row| {
                owner
                    .bind_event_expression(expression, row, "pick(item.id)", true)
                    .unwrap()
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    let mut previous = bind(0);
    for mode in ["retained", "rotating"] {
        for _ in 0..5 {
            let start = std::time::Instant::now();
            for frame in 0..100 {
                let offset = if mode == "retained" {
                    0
                } else {
                    (frame + 1) % 2 * 20
                };
                let next = bind(offset);
                std::hint::black_box(&previous);
                previous = next;
            }
            eprintln!("bind {mode} {:.3}", start.elapsed().as_secs_f64() * 1000.0);
        }
    }
}

#[test]
fn deferred_calls_reuse_only_live_handles_with_matching_loop_locals() {
    let (mut owner, component) = context(
        r#"
<template><button onclick={pick(item.id)} /></template>
<script lang="luau">
picked = 0
local function pick(id) picked = id end
</script>"#,
    );
    let expression = &component.template_expressions[0];
    let bind_row = |owner: &ScriptContext, id: u32| {
        let locals = Map::from_iter([("item".into(), json!({"id": id}))]);
        handle(
            owner
                .bind_event_expression(expression, &locals, "pick(item.id)", true)
                .unwrap()
                .unwrap(),
        )
    };
    let first = bind_row(&owner, 7);
    let same = bind_row(&owner, 7);
    let other = bind_row(&owner, 8);
    assert_eq!(first, same);
    assert_ne!(same, other);
    owner.call_callback(&other, &[]).unwrap();
    assert_eq!(owner.state.get("picked"), Some(json!(8)));
    owner.call_callback(&same, &[]).unwrap();
    assert_eq!(owner.state.get("picked"), Some(json!(7)));

    owner
        .compile_and_execute_component_with_compiled(
            "picked = 0\nlocal function pick(id) picked = id + 10 end",
            &[],
            &component.template_expressions,
        )
        .unwrap();
    let reloaded = bind_row(&owner, 7);
    assert_ne!(first, reloaded);
    assert!(owner.call_callback(&first, &[]).is_err());
    owner.call_callback(&reloaded, &[]).unwrap();
    assert_eq!(owner.state.get("picked"), Some(json!(17)));
}

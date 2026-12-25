use super::super::*;
use mesh_core_capability::CapabilitySet;
use mesh_core_elements::VariableStore;
use mesh_core_expression::compile_expression;
use serde_json::Value;
use std::collections::HashMap;

#[test]
fn if_then_end_executes_conditionally() {
    let caps = CapabilitySet::default();
    let mut ctx = ScriptContext::new("@test/if", caps).unwrap();
    ctx.load_script(
        r#"
a = true
b = false

function run()
    a = not a
    if not a then
        b = true
    end
end
"#,
    )
    .unwrap();

    ctx.call_handler("run", &[]).unwrap();
    assert_eq!(ctx.state.get("a"), Some(Value::Bool(false)));
    assert_eq!(ctx.state.get("b"), Some(Value::Bool(true)));

    ctx.call_handler("run", &[]).unwrap();
    assert_eq!(ctx.state.get("a"), Some(Value::Bool(true)));
    // b stays true — the if branch doesn't reset it
    assert_eq!(ctx.state.get("b"), Some(Value::Bool(true)));
}

#[test]
fn template_expressions_use_component_lexical_scope_and_full_luau() {
    let mut ctx =
        ScriptContext::new("@test/template-expressions", CapabilitySet::default()).unwrap();
    let expressions = vec![
        "add(secret, 2)".to_string(),
        "0 or 5".to_string(),
        "add(item.value, secret)".to_string(),
    ];
    ctx.compile_and_execute_component(
        "local secret = 40\nlocal function add(a, b) return a + b end",
        &[],
        &expressions,
    )
    .unwrap();

    assert_eq!(
        ctx.evaluate_template_expression("add(secret, 2)", &serde_json::Map::new())
            .unwrap()
            .0,
        serde_json::json!(42)
    );
    assert_eq!(
        ctx.evaluate_template_expression("0 or 5", &serde_json::Map::new())
            .unwrap()
            .0,
        serde_json::json!(0)
    );
    let mut locals = serde_json::Map::new();
    locals.insert("item".into(), serde_json::json!({ "value": 2 }));
    assert_eq!(
        ctx.evaluate_template_expression("add(item.value, secret)", &locals)
            .unwrap()
            .0,
        serde_json::json!(42)
    );
}

#[test]
fn compiled_template_semantics_use_the_live_runtime() {
    let expression = compile_expression("enabled and count or fallback").unwrap();
    let mut ctx = ScriptContext::new(
        "@test/compiled-template-semantics",
        CapabilitySet::default(),
    )
    .unwrap();
    ctx.compile_and_execute_component_with_compiled(
        "enabled = true\ncount = 7\nfallback = 9",
        &[],
        &[expression.clone()],
    )
    .unwrap();
    let live = ctx
        .evaluate_compiled_template_expression(&expression, &serde_json::Map::new())
        .unwrap()
        .0;

    assert_eq!(live, Value::from(7));
}

#[test]
fn compiled_translation_semantics_use_the_live_runtime() {
    let expression = compile_expression("t('nav.open')").unwrap();
    let capabilities = CapabilitySet::from_ids(["locale.read"]);
    let mut ctx = ScriptContext::new("@test/compiled-translation-semantics", capabilities).unwrap();
    ctx.set_i18n_translations(HashMap::from([(
        "nav.open".to_string(),
        "Open".to_string(),
    )]));
    ctx.compile_and_execute_component_with_compiled(
        "local t = import(\"mesh.i18n\", \"t\")",
        &[],
        &[expression.clone()],
    )
    .unwrap();
    let live = ctx
        .evaluate_compiled_template_expression(&expression, &serde_json::Map::new())
        .unwrap()
        .0;

    assert_eq!(live, Value::String("Open".into()));
}

#[test]
fn template_expression_reads_gate_unbound_public_member_writes() {
    let mut ctx =
        ScriptContext::new("@test/template-member-reads", CapabilitySet::default()).unwrap();
    ctx.compile_and_execute_component(
        "label = 'ready'\ntelemetry = 0\nfunction update_label() label = 'done' end\nfunction update_telemetry() telemetry = telemetry + 1 end",
        &[],
        &["label".to_string()],
    )
    .unwrap();
    ctx.evaluate_template_expression("label", &serde_json::Map::new())
        .unwrap();
    ctx.mark_template_dependencies_ready();
    ctx.state_mut().clear_dirty();

    ctx.call_handler("update_telemetry", &[]).unwrap();
    assert!(ctx.state().is_dirty());
    assert!(!ctx.dirty_state_affects_template());
    ctx.state_mut().clear_dirty();

    ctx.call_handler("update_label", &[]).unwrap();
    assert!(ctx.dirty_state_affects_template());
}

#[test]
fn a_template_calling_a_helper_rerenders_when_the_helper_inputs_change() {
    let mut ctx = ScriptContext::new("@test/template-helper", CapabilitySet::default()).unwrap();
    ctx.compile_and_execute_component(
        "count = 1\nfunction label() return 'n' .. count end\nfunction bump() count = count + 1 end",
        &[],
        &["label()".to_string()],
    )
    .unwrap();
    let first = ctx
        .evaluate_template_expression("label()", &serde_json::Map::new())
        .unwrap()
        .0;
    assert_eq!(first, Value::String("n1".into()));
    ctx.mark_template_dependencies_ready();
    ctx.state_mut().clear_dirty();

    ctx.call_handler("bump", &[]).unwrap();

    assert!(ctx.dirty_state_affects_template());
    assert_eq!(
        ctx.evaluate_template_expression("label()", &serde_json::Map::new())
            .unwrap()
            .0,
        Value::String("n2".into())
    );
}

#[test]
fn template_member_dependencies_are_conservative_until_first_evaluation_finishes() {
    let mut ctx = ScriptContext::new(
        "@test/template-dependency-readiness",
        CapabilitySet::default(),
    )
    .unwrap();
    ctx.compile_and_execute_component(
        "label = 'ready'; function update() label = label == 'ready' and 'done' or 'ready' end",
        &[],
        &[],
    )
    .unwrap();
    ctx.state_mut().clear_dirty();

    ctx.call_handler("update", &[]).unwrap();
    assert!(ctx.dirty_state_affects_template());

    ctx.state_mut().clear_dirty();
    ctx.mark_template_dependencies_ready();
    ctx.call_handler("update", &[]).unwrap();
    assert!(
        !ctx.dirty_state_affects_template(),
        "an authoritative empty dependency set may skip unrelated writes"
    );
}

#[test]
fn pure_public_member_expressions_reuse_unchanged_values() {
    let mut ctx =
        ScriptContext::new("@test/template-value-cache", CapabilitySet::default()).unwrap();
    let expressions = vec![
        "left".to_string(),
        "right".to_string(),
        "item.value".to_string(),
        "format(left)".to_string(),
    ];
    ctx.compile_and_execute_component(
        "left = 'a'; right = 'b'; function format(value) return '[' .. value .. ']' end; function update_left() left = 'c' end",
        &[],
        &expressions,
    )
    .unwrap();
    ctx.evaluate_template_expression("left", &serde_json::Map::new())
        .unwrap();
    ctx.evaluate_template_expression("right", &serde_json::Map::new())
        .unwrap();
    let mut locals = serde_json::Map::new();
    locals.insert("item".into(), serde_json::json!({ "value": 7 }));
    ctx.evaluate_template_expression("item.value", &locals)
        .unwrap();
    ctx.evaluate_template_expression("format(left)", &serde_json::Map::new())
        .unwrap();
    assert!(ctx.template_expression_cache_contains("left"));
    assert!(ctx.template_expression_cache_contains("right"));
    assert!(!ctx.template_expression_cache_contains("item.value"));
    assert!(!ctx.template_expression_cache_contains("format(left)"));
    ctx.mark_template_dependencies_ready();
    ctx.state_mut().clear_dirty();

    ctx.call_handler("update_left", &[]).unwrap();
    assert_eq!(
        ctx.evaluate_template_expression("right", &serde_json::Map::new())
            .unwrap()
            .0,
        serde_json::json!("b")
    );
    assert_eq!(ctx.template_expression_cache_hits(), 1);
    assert_eq!(
        ctx.evaluate_template_expression("left", &serde_json::Map::new())
            .unwrap()
            .0,
        serde_json::json!("c")
    );
    assert_eq!(ctx.template_expression_cache_hits(), 1);
}

/// A build need not reach every expression: the reader of a changed member may
/// sit in an empty list or an untaken branch.
#[test]
fn template_expression_cache_drops_values_whose_change_no_build_evaluated() {
    let mut ctx =
        ScriptContext::new("@test/template-value-cache", CapabilitySet::default()).unwrap();
    ctx.compile_and_execute_component(
        r#"left, right = "a", "b"
function update_left() left = "c" end
function update_right() right = "d" end"#,
        &[],
        &["left".into(), "right".into()],
    )
    .unwrap();
    let read = |ctx: &ScriptContext, source: &str| {
        ctx.evaluate_template_expression(source, &serde_json::Map::new())
            .unwrap()
            .0
    };
    assert_eq!(read(&ctx, "left"), "a");
    ctx.mark_template_dependencies_ready();

    ctx.call_handler("update_left", &[]).unwrap();
    assert_eq!(read(&ctx, "right"), "b");
    ctx.mark_template_dependencies_ready();

    ctx.call_handler("update_right", &[]).unwrap();
    assert_eq!(read(&ctx, "left"), "c");
}

#[test]
fn template_expression_cache_accumulates_changes_until_template_evaluation() {
    let mut ctx =
        ScriptContext::new("@test/template-value-cache", CapabilitySet::default()).unwrap();
    let expressions = vec!["left".to_string(), "right".to_string()];
    ctx.compile_and_execute_component(
        "left = 'a'; right = 'b'; function update_left() left = 'c' end; function update_right() right = 'd' end",
        &[],
        &expressions,
    )
    .unwrap();
    ctx.evaluate_template_expression("left", &serde_json::Map::new())
        .unwrap();
    ctx.evaluate_template_expression("right", &serde_json::Map::new())
        .unwrap();
    ctx.mark_template_dependencies_ready();
    ctx.state_mut().clear_dirty();

    ctx.call_handler("update_left", &[]).unwrap();
    ctx.call_handler("update_right", &[]).unwrap();

    assert_eq!(
        ctx.evaluate_template_expression("left", &serde_json::Map::new())
            .unwrap()
            .0,
        serde_json::json!("c")
    );
    assert_eq!(
        ctx.evaluate_template_expression("right", &serde_json::Map::new())
            .unwrap()
            .0,
        serde_json::json!("d")
    );
}

#[test]
fn workspace_component_uses_provider_ids_and_display_order() {
    let repository = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let source = std::fs::read_to_string(
        repository.join("modules/frontend/workspaces-widget/src/main.mesh"),
    )
    .unwrap();
    let component = mesh_core_component::parse_component(&source).unwrap();
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(repository.join("modules/interfaces/wm/module.json")).unwrap(),
    )
    .unwrap();
    let mut catalog = mesh_core_service::InterfaceCatalog::default();
    catalog.register_contract(
        mesh_core_service::parse_interface_contract(
            "mesh.wm",
            "1.1",
            &manifest["mesh"]["interface"]["contract"],
        )
        .unwrap(),
    );
    catalog.register_provider(mesh_core_service::InterfaceProvider {
        interface: "mesh.wm".into(),
        version: Some("1.1".into()),
        base_module: Some("@mesh/wm-interface".into()),
        provider_module: "@test/wm".into(),
        backend_name: "Test compositor".into(),
        priority: 1,
    });
    let mut context = ScriptContext::new(
        "@test/workspaces",
        CapabilitySet::from_ids(["service.wm.read", "service.wm.control"]),
    )
    .unwrap();
    context.set_interface_catalog(catalog);
    let mut libraries = crate::LuauLibraries::default();
    libraries.insert(
        "@mesh/workspaces",
        &repository.join("modules/frontend/workspaces/lib"),
    );
    context.set_luau_libraries(libraries);
    context
        .compile_and_execute_component_with_compiled(
            &component.script.unwrap().source,
            &[],
            &component.template_expressions,
        )
        .unwrap();
    context.apply_service_payload(
        "wm",
        &serde_json::json!({"available":true,"active_workspace":99,"workspaces":[
            {"id":42,"name":"code","windows":2,"index":1,"output":"DP-1"},
            {"id":99,"name":"mail","windows":1,"index":1,"output":"DP-2"},
            {"id":-1337,"name":"notes","windows":1}
        ]}),
    );
    assert!(context.run_reactive_effects().is_empty());
    let items = context.state.get("workspace_items").unwrap();
    assert_eq!(items[0]["id"], serde_json::json!(42));
    assert_eq!(items[1]["label"], serde_json::json!("mail"));
    assert_eq!(
        context.state.get("active_offset"),
        Some(serde_json::json!(26))
    );
    context
        .call_handler("onSwitch", &[serde_json::json!(-1337)])
        .unwrap();
    assert_eq!(
        context.state.get("ws_active"),
        Some(serde_json::json!(-1337))
    );
    assert_eq!(
        context.state.get("active_offset"),
        Some(serde_json::json!(52))
    );
    let events = context.drain_published_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].payload["id"], serde_json::json!(-1337));
}

// cargo test -p mesh-core-scripting --release --lib -- template_expression_call_profile --ignored --nocapture
#[test]
#[ignore = "release-only template expression call profile"]
fn template_expression_call_profile() {
    let row_expression = "item.name .. ' ' .. tostring(index) .. suffix";
    let member_expressions = (0..20)
        .map(|index| format!("count + {index}"))
        .collect::<Vec<_>>();
    let mut expressions = vec![row_expression.to_string()];
    expressions.extend(member_expressions.iter().cloned());
    let mut ctx = ScriptContext::new("@mesh/profile", CapabilitySet::default()).unwrap();
    ctx.compile_and_execute_component("count = 1\nsuffix = '!'", &[], &expressions)
        .unwrap();
    let rows = (0..200)
        .map(|index| {
            let mut locals = serde_json::Map::new();
            locals.insert(
                "item".into(),
                serde_json::json!({ "name": format!("row {index}") }),
            );
            locals.insert("index".into(), serde_json::json!(index));
            locals
        })
        .collect::<Vec<_>>();
    let empty = serde_json::Map::new();
    let frames = 50u32;
    let started = std::time::Instant::now();
    for _ in 0..frames {
        for locals in &rows {
            std::hint::black_box(
                ctx.evaluate_template_expression(row_expression, locals)
                    .unwrap(),
            );
        }
    }
    let row_time = started.elapsed();
    let started = std::time::Instant::now();
    for _ in 0..frames {
        for _ in 0..10 {
            for expression in &member_expressions {
                std::hint::black_box(
                    ctx.evaluate_template_expression(expression, &empty)
                        .unwrap(),
                );
            }
        }
    }
    let member_time = started.elapsed();
    let row_calls = f64::from(frames) * 200.0;
    let member_calls = f64::from(frames) * 200.0;
    eprintln!(
        "{row_calls} row calls with locals: {row_time:?} ({:.2} us/call); {member_calls} empty-locals calls: {member_time:?} ({:.2} us/call)",
        row_time.as_secs_f64() * 1e6 / row_calls,
        member_time.as_secs_f64() * 1e6 / member_calls,
    );
}

#[test]
fn host_props_invalidate_cached_expressions_after_other_public_writes() {
    for batch in [false, true] {
        let mut ctx =
            ScriptContext::new("@test/host-props-cache", CapabilitySet::default()).unwrap();
        ctx.compile_and_execute_component(
            "props = { width = 'auto' }; telemetry = 0; function tick() telemetry += 1 end",
            &[],
            &["props.width".into()],
        )
        .unwrap();
        assert_eq!(
            ctx.evaluate_template_expression("props.width", &serde_json::Map::new())
                .unwrap()
                .0,
            serde_json::json!("auto")
        );
        ctx.mark_template_dependencies_ready();
        ctx.consume_template_changes();
        ctx.call_handler("tick", &[]).unwrap();
        let props = serde_json::json!({"width":"500px"});
        if batch {
            ctx.set_member_states(&HashMap::from([("props".into(), props)]), true)
                .unwrap();
        } else {
            ctx.set_member_state("props", props).unwrap();
        }
        assert_eq!(
            ctx.evaluate_template_expression("props.width", &serde_json::Map::new())
                .unwrap()
                .0,
            serde_json::json!("500px"),
            "batch={batch}: a host prop change must not reuse the old expression value"
        );
        assert!(ctx.dirty_state_affects_template());
    }
}

#[test]
fn javascript_components_dispatch_into_live_template_state() {
    for (lang, annotation) in [("js", ""), ("typescript", ": number")] {
        let source = format!(
            r#"
            <template><button on:click="dispatch">{{model.count}}</button></template>
            <script lang="{lang}">
                const model = {{ count: 2 }};
                function dispatch(step{annotation}) {{ model.count += step }}
            </script>"#,
        );
        let component = mesh_core_component::parser::parse_component(&source).unwrap();
        let expression = compile_expression("model.count").unwrap();
        let mut ctx = ScriptContext::new("@test/js-counter", CapabilitySet::default()).unwrap();
        ctx.execute_javascript_component(component.script.as_ref().unwrap(), &[expression.clone()])
            .unwrap();
        assert_eq!(
            ctx.evaluate_compiled_template_expression(&expression, &Default::default())
                .unwrap()
                .0,
            2
        );
        ctx.call_handler("dispatch", &[Value::from(3)]).unwrap();
        assert_eq!(
            ctx.evaluate_compiled_template_expression(&expression, &Default::default())
                .unwrap()
                .0,
            5
        );
    }
}

#[test]
fn javascript_instances_have_private_globals() {
    let source = r#"<template><text>{model}</text></template><script lang="js">
        globalThis.count = 0;
        let model = 0;
        function dispatch() { model = ++globalThis.count; }
    </script>"#;
    let component = mesh_core_component::parser::parse_component(source).unwrap();
    let mut contexts: Vec<_> = (0..2)
        .map(|_| {
            let mut ctx =
                ScriptContext::new("@test/js-instance", CapabilitySet::default()).unwrap();
            ctx.execute_javascript_component(component.script.as_ref().unwrap(), &[])
                .unwrap();
            ctx
        })
        .collect();
    for index in [0, 0, 1] {
        contexts[index].call_handler("dispatch", &[]).unwrap();
    }
    assert_eq!(contexts[0].state.get("model"), Some(Value::from(2)));
    assert_eq!(contexts[1].state.get("model"), Some(Value::from(1)));
}

#[test]
fn javascript_async_dispatch_reports_the_synchronous_contract() {
    let source = r#"<template><text>{model}</text></template><script lang="js">
        const model = 4;
        async function dispatch() { return model; }
    </script>"#;
    let component = mesh_core_component::parser::parse_component(source).unwrap();
    let mut ctx = ScriptContext::new("@test/js-async", CapabilitySet::default()).unwrap();
    ctx.execute_javascript_component(component.script.as_ref().unwrap(), &[])
        .unwrap();
    let error = ctx.call_handler("dispatch", &[]).unwrap_err();
    assert!(error.to_string().contains("synchronously"), "{error}");
}

#[test]
fn javascript_runaway_action_is_interrupted() {
    let source = r#"<template><text>{model}</text></template><script lang="js">
        const model = 4;
        function dispatch() { while (true) {} }
    </script>"#;
    let component = mesh_core_component::parser::parse_component(source).unwrap();
    let mut ctx = ScriptContext::new("@test/js-spin", CapabilitySet::default()).unwrap();
    ctx.execute_javascript_component(component.script.as_ref().unwrap(), &[])
        .unwrap();
    assert!(ctx.call_handler("dispatch", &[]).is_err());
    assert_eq!(ctx.state.get("model"), Some(Value::from(4)));
}

#[test]
fn javascript_failed_restore_preserves_previous_state() {
    let root = super::common::temp_storage_root("javascript-restore");
    let mount = |save: &str, restore: &str| {
        let source = format!(
            r#"<template><text>{{model}}</text></template>
            <script lang="js">
            let model = 0;
            function saveState() {{ {save} }}
            function restoreState(saved) {{ {restore} }}
            </script>"#
        );
        let component = mesh_core_component::parser::parse_component(&source).unwrap();
        let mut ctx = ScriptContext::new_with_storage_root(
            "@test/js-history",
            CapabilitySet::default(),
            &root,
        )
        .unwrap();
        ctx.execute_javascript_component(component.script.as_ref().unwrap(), &[])
            .unwrap();
        ctx
    };
    let mut first = mount("return [null, {}, 17]", "");
    first.call_init().unwrap();
    first.call_handler("unmount", &[]).unwrap();
    let mut broken = mount("return []", "throw Error('migration failed')");
    assert!(broken.call_init().is_err());
    broken.call_handler("unmount", &[]).unwrap();
    let mut next = mount("return Promise.resolve(0)", "model = JSON.stringify(saved)");
    next.call_init().unwrap();
    assert_eq!(next.state.get("model"), Some(Value::from("[null,{},17]")));
    let error = next.call_handler("unmount", &[]).unwrap_err();
    assert!(error.to_string().contains("synchronously"), "{error}");
}

#[test]
fn style_directive_values_evaluate_once_without_opaque_reads() {
    let mut ctx = ScriptContext::new("@test/style-directive", CapabilitySet::default()).unwrap();
    let helper = mesh_core_expression::STYLE_DECLARATION_HELPER;
    let style = format!(
        r#""gap: 1px; " .. {helper}("color", (probe.tint)) .. {helper}("opacity", (hidden))"#
    );
    ctx.compile_and_execute_component(
        r#"
reads = 0
hidden = false
probe = setmetatable({}, { __index = function(_, key) reads += 1; return "red" end })
unrelated = 0
function reveal() hidden = 0.5 end
function touch() unrelated = 1 end
"#,
        &[],
        std::slice::from_ref(&style),
    )
    .unwrap();
    let evaluate = |ctx: &ScriptContext| {
        ctx.evaluate_template_expression(&style, &serde_json::Map::new())
            .unwrap()
            .0
    };
    assert_eq!(evaluate(&ctx), serde_json::json!("gap: 1px; color: red; "));
    ctx.sync_state_from_lua();
    assert_eq!(ctx.state.get("reads"), Some(serde_json::json!(1)));
    ctx.mark_template_dependencies_ready();
    ctx.call_handler("reveal", &[]).unwrap();
    let (readers, _) = ctx.template_expressions_reading_changes().unwrap();
    assert_eq!(readers, [style.clone()]);
    assert_eq!(
        evaluate(&ctx),
        serde_json::json!("gap: 1px; color: red; opacity: 0.5; ")
    );
    assert!(!ctx.observes_state_member(helper));
    ctx.consume_template_changes();
    ctx.call_handler("touch", &[]).unwrap();
    assert!(
        !ctx.dirty_state_affects_template(),
        "the helper call must not make the binding read every member"
    );
}

/// A host integer and the same number computed by Luau (`64` and `64.0` in
/// JSON) are one value. Storing either over the other, alone or inside a
/// table member, is not a mutation.
#[test]
fn table_globals_sync_in_place_edits_and_skip_untouched_tables() {
    let mut ctx = ScriptContext::new("@test/table-sync", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
rows = { { name = "a" }, { name = "b" } }
other = 0
local alias = rows
function edit() alias[2].name = "c" end
function touch_other() other = other + 1 end
"#,
    )
    .unwrap();
    ctx.call_handler("touch_other", &[]).unwrap();
    assert_eq!(ctx.state.get("other"), Some(serde_json::json!(1)));
    assert_eq!(
        ctx.state.get("rows"),
        Some(serde_json::json!([{ "name": "a" }, { "name": "b" }]))
    );
    ctx.call_handler("edit", &[]).unwrap();
    assert_eq!(
        ctx.state.get("rows"),
        Some(serde_json::json!([{ "name": "a" }, { "name": "c" }])),
        "an edit through a local alias still syncs"
    );
}

#[test]
fn integer_and_double_forms_of_a_number_are_not_a_mutation() {
    let mut state = crate::ScriptState::new();
    state.set("config", serde_json::json!({ "size": 64, "items": [1, 2.5], "name": "dock" }));
    state.set("size", serde_json::json!(64));
    let generation = state.mutation_generation();
    state.set("config", serde_json::json!({ "size": 64.0, "items": [1.0, 2.5], "name": "dock" }));
    state.set("size", serde_json::json!(64.0));
    assert_eq!(state.mutation_generation(), generation);
    state.set("config", serde_json::json!({ "size": 65.0, "items": [1.0, 2.5], "name": "dock" }));
    assert_ne!(state.mutation_generation(), generation);
}

#[test]
fn template_loop_shares_cached_rows_until_the_source_changes() {
    use std::sync::Arc;
    let mut ctx = ScriptContext::new("@test/loop-cache", CapabilitySet::default()).unwrap();
    ctx.compile_and_execute_component(
        r#"
        rows = {{id = "original"}}
        label = "old"
        function relabel() label = "new" end
        function replace() rows = {{id = "replacement"}} end
        "#,
        &[],
        &["rows".into(), "label".into()],
    )
    .unwrap();
    let expr = compile_expression("rows").unwrap();
    let (initial, _) = ctx.evaluate_template_iterable(&expr, None).unwrap();
    ctx.mark_template_dependencies_ready();
    ctx.state_mut().clear_dirty();
    ctx.call_handler("relabel", &[]).unwrap();
    let (cached, _) = ctx.evaluate_template_iterable(&expr, None).unwrap();
    assert!(Arc::ptr_eq(&initial, &cached));
    ctx.call_handler("replace", &[]).unwrap();
    let (replacement, _) = ctx.evaluate_template_iterable(&expr, None).unwrap();
    assert_eq!(initial[0]["id"], "original");
    assert_eq!(replacement[0]["id"], "replacement");
}

#[test]
fn a_function_valued_template_expression_names_the_callback_attribute_rule() {
    let mut ctx = ScriptContext::new("@test/function-value", CapabilitySet::default()).unwrap();
    ctx.compile_and_execute_component(
        "local function choose() end\nactions = { pick = choose }",
        &[],
        &["choose".to_string(), "actions.pick".to_string()],
    )
    .unwrap();
    for source in ["choose", "actions.pick"] {
        let expression = compile_expression(source).unwrap();
        let error = ctx
            .evaluate_compiled_template_expression(&expression, &serde_json::Map::new())
            .unwrap_err()
            .to_string();
        assert!(error.contains(&format!("`{source}` is a function")), "{error}");
        assert!(error.contains(&format!("onpick={{{source}}}")), "{error}");
    }
}

fn located_component(script: &str, expressions: &[&str]) -> ScriptContext {
    let mut ctx = ScriptContext::new("@mesh/test", CapabilitySet::default()).unwrap();
    ctx.set_script_origin(ScriptOrigin {
        name: "@mesh/test/src/main.mesh".into(),
        first_line: 10,
        expression_positions: HashMap::from([
            ("missing.field".to_string(), (4, 9)),
            ("explode()".to_string(), (5, 12)),
        ]),
    });
    let expressions: Vec<String> = expressions.iter().map(|e| e.to_string()).collect();
    ctx.compile_and_execute_component(script, &[], &expressions)
        .unwrap();
    ctx
}

#[test]
fn script_errors_name_the_file_and_its_line() {
    let mut ctx = located_component("\nfunction boom()\n    error(\"boom\")\nend\n", &[]);
    let error = ctx.call_handler("boom", &[]).unwrap_err().to_string();
    assert!(error.contains("@mesh/test/src/main.mesh:12: boom"), "{error}");
}

#[test]
fn template_expression_errors_name_their_file_position() {
    let ctx = located_component(
        "\nfunction explode()\n    error(\"inside\")\nend\n",
        &["missing.field", "explode()"],
    );
    let locals = serde_json::Map::new();

    let error = ctx
        .evaluate_template_expression("missing.field", &locals)
        .unwrap_err()
        .to_string();
    assert!(error.contains("@mesh/test/src/main.mesh:4:9: "), "{error}");
    assert!(error.contains("attempt to index nil"), "{error}");
    // The appended closure's own chunk line means nothing in the file.
    assert_eq!(error.matches("@mesh/test/src/main.mesh:").count(), 1, "{error}");

    // A script function the expression called keeps its own line too.
    let error = ctx
        .evaluate_template_expression("explode()", &locals)
        .unwrap_err()
        .to_string();
    assert!(error.contains("@mesh/test/src/main.mesh:5:12: "), "{error}");
    assert!(error.contains("@mesh/test/src/main.mesh:12: inside"), "{error}");
}

#[test]
fn loop_variable_shadows_a_script_local_of_the_same_name() {
    use std::sync::Arc;
    let mut ctx = ScriptContext::new("@test/loop-shadow", CapabilitySet::default()).unwrap();
    ctx.set_template_loop_variables(vec!["meter".into()]);
    ctx.compile_and_execute_component(
        r#"
        local function meter(value) return "fn:" .. tostring(value) end
        function outside() return meter(1) end
        "#,
        &[],
        &["meter.level".into(), "meter".into(), "outside()".into()],
    )
    .unwrap();
    let locals = Arc::new(mesh_core_elements::TemplateLocals::bind(
        None,
        "meter",
        serde_json::json!({"level": 7}),
    ));
    let eval = |source: &str, locals: Option<&Arc<mesh_core_elements::TemplateLocals>>| {
        ctx.evaluate_compiled_template_expression_in(&compile_expression(source).unwrap(), locals)
    };
    assert_eq!(eval("meter.level", Some(&locals)).unwrap().0, serde_json::json!(7));
    assert_eq!(eval("outside()", None).unwrap().0, serde_json::json!("fn:1"));
}

#[test]
fn loop_variable_name_leaves_a_script_member_assignable() {
    use std::sync::Arc;
    let mut ctx = ScriptContext::new("@test/loop-member", CapabilitySet::default()).unwrap();
    ctx.set_template_loop_variables(vec!["tab".into()]);
    ctx.compile_and_execute_component(
        "tab = \"a\"\n",
        &[],
        &["tab".into(), "(function() tab = \"b\" end)()".into()],
    )
    .unwrap();
    let locals = Arc::new(mesh_core_elements::TemplateLocals::bind(None, "tab", serde_json::json!("loop")));
    let eval = |ctx: &mut ScriptContext, source: &str, locals: Option<&Arc<mesh_core_elements::TemplateLocals>>| {
        ctx.evaluate_compiled_template_expression_in(&compile_expression(source).unwrap(), locals)
    };
    assert_eq!(eval(&mut ctx, "tab", Some(&locals)).unwrap().0, serde_json::json!("loop"));
    eval(&mut ctx, "(function() tab = \"b\" end)()", None).unwrap();
    assert_eq!(eval(&mut ctx, "tab", None).unwrap().0, serde_json::json!("b"));
}

use super::super::*;
use mesh_core_capability::CapabilitySet;
use mesh_core_elements::VariableStore;
use serde_json::Value;

#[test]
fn mesh_request_redraw_marks_dirty_without_global_change() {
    let caps = CapabilitySet::default();
    let mut ctx = ScriptContext::new("@test/redraw", caps).unwrap();
    ctx.load_script(
        r#"
function request()
    mesh.ui.request_redraw()
end
"#,
    )
    .unwrap();

    ctx.state.clear_dirty();
    ctx.call_handler("request", &[]).unwrap();
    assert!(ctx.state.is_dirty());

    ctx.state.clear_dirty();
    ctx.sync_state_from_lua();
    assert!(!ctx.state.is_dirty());
}

#[test]
fn sync_state_from_lua_discovers_new_globals_from_write_log() {
    let caps = CapabilitySet::default();
    let mut ctx = ScriptContext::new("@test/write-log", caps).unwrap();
    ctx.load_script(
        r#"
count = 1

function add_later()
    late_value = count + 41
end
"#,
    )
    .unwrap();

    assert_eq!(ctx.state.get("late_value"), None);
    ctx.call_handler("add_later", &[]).unwrap();
    assert_eq!(ctx.state.get("late_value"), Some(Value::from(42)));
    assert!(ctx.has_user_global_key_for_test("late_value"));
}

#[test]
fn handler_only_context_discovers_late_global_without_repeating_full_scan() {
    let mut ctx =
        ScriptContext::new("@test/handler-only-write-log", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
function add_later()
    late_value = 42
end
"#,
    )
    .unwrap();

    assert!(ctx.state().keys().is_empty());
    ctx.call_handler("add_later", &[]).unwrap();
    assert_eq!(ctx.state.get("late_value"), Some(Value::from(42)));
    assert!(ctx.has_user_global_key_for_test("late_value"));
}

#[test]
fn nil_writes_remove_public_state_and_invalidate_template_dependencies() {
    let mut ctx = ScriptContext::new("@test/nil-deletion", CapabilitySet::default()).unwrap();
    ctx.compile_and_execute_component(
        "visible = 'shown'\ndetails = { title = 'ready' }\nfunction clear() visible = nil; details = nil end\nfunction restore() visible = 'restored' end",
        &[],
        &["visible".to_string(), "details".to_string()],
    )
    .unwrap();

    ctx.evaluate_template_expression("visible", &serde_json::Map::new())
        .unwrap();
    ctx.evaluate_template_expression("details", &serde_json::Map::new())
        .unwrap();
    ctx.mark_template_dependencies_ready();
    ctx.state_mut().clear_dirty();
    let previous_generation = ctx.state().mutation_generation();

    ctx.call_handler("clear", &[]).unwrap();

    assert_eq!(ctx.state().get("visible"), None);
    assert_eq!(ctx.state().get("details"), None);
    assert!(!ctx.state().keys().contains(&"visible".to_string()));
    assert!(!ctx.state().keys().contains(&"details".to_string()));
    assert!(ctx.state().is_dirty());
    assert!(ctx.dirty_state_affects_template());
    assert!(ctx.state().mutation_generation() > previous_generation);

    ctx.state_mut().clear_dirty();
    ctx.call_handler("restore", &[]).unwrap();
    assert_eq!(ctx.state().get("visible"), Some(Value::from("restored")));
}

#[test]
fn side_channel_pending_flag_drains_published_events() {
    let capabilities = CapabilitySet::from_ids(["service.debug.control"]);
    let mut ctx = ScriptContext::new("@mesh/debug-inspector", capabilities).unwrap();
    ctx.load_script(
        r#"
function publish()
    mesh.events.publish("shell.toggle-debug-overlay", {})
end
"#,
    )
    .unwrap();

    assert!(!ctx.pending_side_channels_for_test());
    ctx.call_lua_function_without_sync_for_test("publish")
        .unwrap();
    assert!(ctx.pending_side_channels_for_test());

    let events = ctx.drain_published_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].channel, "shell.toggle-debug-overlay");
    assert!(!ctx.pending_side_channels_for_test());
}

#[test]
fn nested_and_shared_table_edits_sync_every_global_that_reaches_them() {
    let mut ctx = ScriptContext::new("@test/shared-tables", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
local row = { name = "a", tags = { "x" } }
first = { row }
second = { pick = row }
function rename() row.name = "b" end
function retag() row.tags[1] = "y" end
function unchanged() end
"#,
    )
    .unwrap();
    ctx.call_handler("unchanged", &[]).unwrap();
    let generation = ctx.state.mutation_generation();
    ctx.call_handler("unchanged", &[]).unwrap();
    assert_eq!(ctx.state.mutation_generation(), generation);

    ctx.call_handler("rename", &[]).unwrap();
    assert_eq!(
        ctx.state.get("first"),
        Some(serde_json::json!([{ "name": "b", "tags": ["x"] }]))
    );
    assert_eq!(
        ctx.state.get("second"),
        Some(serde_json::json!({ "pick": { "name": "b", "tags": ["x"] } }))
    );
    ctx.call_handler("retag", &[]).unwrap();
    assert_eq!(
        ctx.state.get("second"),
        Some(serde_json::json!({ "pick": { "name": "b", "tags": ["y"] } }))
    );
}

#[test]
fn frozen_tables_skip_rewalks_but_still_sync_replacements_and_mutable_children() {
    let mut ctx = ScriptContext::new("@test/frozen-tables", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
local live = { count = 1 }
catalog = table.freeze({ table.freeze({ name = "a" }), table.freeze({ name = "b" }) })
mixed = table.freeze({ fixed = table.freeze({ 1, 2 }), live = live })
function bump() live.count += 1 end
function replace() catalog = table.freeze({ catalog[2], table.freeze({ name = "c" }) }) end
function same() catalog = table.freeze({ catalog[1], catalog[2] }) end
"#,
    )
    .unwrap();
    ctx.call_handler("bump", &[]).unwrap();
    assert_eq!(
        ctx.state.get("mixed"),
        Some(serde_json::json!({ "fixed": [1, 2], "live": { "count": 2 } })),
        "a frozen table still syncs edits to a mutable child"
    );
    ctx.call_handler("bump", &[]).unwrap();
    assert_eq!(
        ctx.state.get("mixed"),
        Some(serde_json::json!({ "fixed": [1, 2], "live": { "count": 3 } }))
    );

    let generation = ctx.state.mutation_generation();
    ctx.call_handler("same", &[]).unwrap();
    assert_eq!(
        ctx.state.mutation_generation(),
        generation,
        "a new frozen table of cached frozen rows with equal content is no change"
    );
    ctx.call_handler("replace", &[]).unwrap();
    assert_eq!(
        ctx.state.get("catalog"),
        Some(serde_json::json!([{ "name": "b" }, { "name": "c" }]))
    );
}

#[test]
fn a_cleared_global_is_published_again_when_it_is_reassigned() {
    for initial in ["{ id = 1 }", "1"] {
        for (assigned, expected) in [
            ("{ id = 2 }", serde_json::json!({ "id": 2 })),
            ("'again'", serde_json::json!("again")),
            ("computed(function() return base + 1 end)", serde_json::json!(5)),
        ] {
            let mut ctx =
                ScriptContext::new("@test/cleared-global", CapabilitySet::default()).unwrap();
            ctx.load_script(&format!(
                "base = 4\nitem = {initial}\n\
                 function clear() item = nil end\n\
                 function noop() end\n\
                 function assign() item = {assigned} end",
            ))
            .unwrap();
            ctx.call_handler("clear", &[]).unwrap();
            assert_eq!(ctx.state().get("item"), None);
            ctx.call_handler("noop", &[]).unwrap();
            assert_eq!(ctx.state().get("item"), None);
            ctx.call_handler("assign", &[]).unwrap();
            assert_eq!(ctx.state().get("item"), Some(expected), "{initial} -> {assigned}");
        }
    }
}

#[test]
#[ignore = "release profile for handler synchronization of unchanged globals"]
fn unchanged_global_sync_profile() {
    let globals = |value: &str| {
        (0..12).map(|index| format!("t{index} = {value}\n")).collect::<String>()
    };
    for (label, initial) in [
        ("12 small tables", "{ id = 1, name = 'x' }"),
        ("12 cleared globals", "{ id = 1 }"),
        ("12 scalars", "1"),
    ] {
        let mut context =
            ScriptContext::new("@test/sync-profile", CapabilitySet::default()).unwrap();
        context
            .load_script(&format!(
                "{}function clear()\n{}end\nfunction noop() end",
                globals(initial),
                globals("nil"),
            ))
            .unwrap();
        if label.contains("cleared") {
            context.call_handler("clear", &[]).unwrap();
        }
        for _ in 0..5 {
            let started = crate::policy::thread_cpu_us();
            for _ in 0..5_000 {
                context.call_handler("noop", &[]).unwrap();
            }
            let spent = crate::policy::thread_cpu_us() - started;
            println!("{label}: {:.2} us per handler", spent as f64 / 5_000.0);
        }
    }
}

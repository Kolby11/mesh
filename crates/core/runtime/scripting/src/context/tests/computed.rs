use super::common::audio_catalog;
use crate::{ScriptContext, ScriptOrigin};
use mesh_core_capability::CapabilitySet;
use mesh_core_elements::VariableStore;
use serde_json::json;
use std::collections::HashMap;

fn context(name: &str, source: &str) -> ScriptContext {
    let mut ctx = ScriptContext::new(name, CapabilitySet::default()).unwrap();
    ctx.load_script(source).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx
}

#[test]
fn a_local_computed_runs_only_when_called_and_caches_its_value() {
    let mut ctx = context(
        "@test/computed-lazy",
        r#"
base = 2
local count = 0
local doubled = computed(function() count += 1; return base * 2 end)
function report() runs = count end
function read_twice() first = doubled(); second = doubled(); report() end
function change() base = 5 end
"#,
    );
    ctx.call_handler("report", &[]).unwrap();
    assert_eq!(ctx.state().get("runs"), Some(json!(0)), "not evaluated before a read");
    ctx.call_handler("read_twice", &[]).unwrap();
    assert_eq!(ctx.state().get("first"), Some(json!(4)));
    assert_eq!(ctx.state().get("second"), Some(json!(4)));
    assert_eq!(ctx.state().get("runs"), Some(json!(1)), "the second read is cached");
    ctx.call_handler("change", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("report", &[]).unwrap();
    assert_eq!(ctx.state().get("runs"), Some(json!(1)), "a write does not evaluate it");
    ctx.call_handler("read_twice", &[]).unwrap();
    assert_eq!(ctx.state().get("first"), Some(json!(10)));
    assert_eq!(ctx.state().get("runs"), Some(json!(2)));
}

#[test]
fn a_computed_global_reads_as_its_value_and_may_read_later_declarations() {
    let mut ctx = context(
        "@test/computed-global",
        r#"
label = computed(function() return prefix .. ":" .. count end)
prefix = "items"
count = 1
function bump() count += 1; seen = label end
"#,
    );
    assert_eq!(ctx.state().get("label"), Some(json!("items:1")));
    ctx.call_handler("bump", &[]).unwrap();
    assert_eq!(
        ctx.state().get("seen"),
        Some(json!("items:2")),
        "a handler reads the new value right after the write"
    );
    assert_eq!(ctx.state().get("label"), Some(json!("items:2")));
}

#[test]
fn computeds_rerun_only_for_their_own_inputs() {
    let mut ctx = context(
        "@test/computed-minimal",
        r#"
left = 1
right = 1
noise = 0
local runs = { left = 0, right = 0 }
left_label = computed(function() runs.left += 1; return "L" .. left end)
right_label = computed(function() runs.right += 1; return "R" .. right end)
function report() left_runs = runs.left; right_runs = runs.right end
function change_left() left += 1; report() end
function change_noise() noise += 1; report() end
"#,
    );
    ctx.call_handler("report", &[]).unwrap();
    assert_eq!(ctx.state().get("left_runs"), Some(json!(1)));
    assert_eq!(ctx.state().get("right_runs"), Some(json!(1)));
    ctx.call_handler("change_noise", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("left_runs"), Some(json!(1)));
    assert_eq!(ctx.state().get("right_runs"), Some(json!(1)));
    ctx.call_handler("change_left", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("left_label"), Some(json!("L2")));
    ctx.call_handler("report", &[]).unwrap();
    assert_eq!(ctx.state().get("left_runs"), Some(json!(2)));
    assert_eq!(ctx.state().get("right_runs"), Some(json!(1)));
}

#[test]
fn an_equal_result_does_not_reach_readers() {
    let mut ctx = context(
        "@test/computed-equal",
        r#"
value = 4
local runs = { reader = 0, effect = 0 }
local even = computed(function() return { even = value % 2 == 0 } end)
label = computed(function() runs.reader += 1; return even().even and "even" or "odd" end)
effect(function() local _ = even(); runs.effect += 1 end)
function report() reader_runs = runs.reader; effect_runs = runs.effect end
function add_two() value += 2 end
function add_one() value += 1 end
"#,
    );
    assert_eq!(ctx.state().get("label"), Some(json!("even")));
    ctx.call_handler("report", &[]).unwrap();
    assert_eq!(ctx.state().get("reader_runs"), Some(json!(1)));
    assert_eq!(ctx.state().get("effect_runs"), Some(json!(1)));
    ctx.call_handler("add_two", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("report", &[]).unwrap();
    assert_eq!(ctx.state().get("reader_runs"), Some(json!(1)));
    assert_eq!(ctx.state().get("effect_runs"), Some(json!(1)));
    ctx.call_handler("add_one", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("report", &[]).unwrap();
    assert_eq!(ctx.state().get("label"), Some(json!("odd")));
    assert_eq!(ctx.state().get("reader_runs"), Some(json!(2)));
    assert_eq!(ctx.state().get("effect_runs"), Some(json!(2)));
}

#[test]
fn nested_computeds_chain_through_locals_and_globals() {
    let mut ctx = context(
        "@test/computed-nested",
        r#"
items = { "pear", "apple", "fig" }
query = ""
local catalog = computed(function()
    local rows = {}
    for _, item in items do rows[#rows + 1] = { key = item } end
    return rows
end)
filtered = computed(function()
    local list = {}
    for _, row in catalog() do
        if query == "" or string.find(row.key, query, 1, true) then list[#list + 1] = row.key end
    end
    return list
end)
count = computed(function() return #filtered end)
function search(value) query = value end
function add(item) table.insert(items, item) end
"#,
    );
    assert_eq!(ctx.state().get("filtered"), Some(json!(["pear", "apple", "fig"])));
    assert_eq!(ctx.state().get("count"), Some(json!(3)));
    ctx.call_handler("search", &[json!("p")]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("filtered"), Some(json!(["pear", "apple"])));
    assert_eq!(ctx.state().get("count"), Some(json!(2)));
    ctx.call_handler("add", &[json!("plum")]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(
        ctx.state().get("filtered"),
        Some(json!(["pear", "apple", "plum"])),
        "an in-place edit of a table input reaches the chain"
    );
    assert_eq!(ctx.state().get("count"), Some(json!(3)));
}

#[test]
fn computeds_track_only_the_service_fields_they_read() {
    let mut ctx = ScriptContext::new(
        "@test/computed-service",
        CapabilitySet::from_ids(["service.audio.read"]),
    )
    .unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.apply_service_payload("audio", &json!({"percent": 10, "muted": false}));
    ctx.load_script(
        r#"
local audio = require("mesh.audio@>=1.0")
local count = 0
level = computed(function() count += 1; return audio.percent .. "%" end)
function report() runs = count end
"#,
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("level"), Some(json!("10%")));
    ctx.apply_service_payload("audio", &json!({"percent": 10, "muted": true}));
    assert!(!ctx.reactive_effects_need_run());
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("report", &[]).unwrap();
    assert_eq!(ctx.state().get("runs"), Some(json!(1)));
    ctx.apply_service_payload("audio", &json!({"percent": 30, "muted": true}));
    assert!(ctx.reactive_effects_need_run());
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("level"), Some(json!("30%")));
    ctx.call_handler("report", &[]).unwrap();
    assert_eq!(ctx.state().get("runs"), Some(json!(2)));
}

#[test]
fn a_failing_computed_reports_its_name_file_and_line_and_recovers() {
    let mut ctx = ScriptContext::new("@test/computed-error", CapabilitySet::default()).unwrap();
    ctx.set_script_origin(ScriptOrigin {
        name: "@test/computed-error/src/main.mesh".into(),
        first_line: 20,
        expression_positions: HashMap::new(),
    });
    ctx.compile_and_execute_component(
        r#"value = 1
broken = false
label = computed(function()
    if broken then error("no label") end
    return "v" .. value
end)
function breakit() broken = true end
function fix() broken = false; value = 2 end
function read() seen = label end
"#,
        &[],
        &[],
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("breakit", &[]).unwrap();
    let errors = ctx.run_reactive_effects();
    assert_eq!(errors.len(), 1, "{errors:?}");
    let message = errors[0].to_string();
    assert!(message.contains("computed label"), "{message}");
    assert!(message.contains("main.mesh:23"), "{message}");
    assert!(message.contains("no label"), "{message}");
    assert_eq!(ctx.state().get("label"), Some(json!("v1")), "keeps the last value");
    assert!(ctx.run_reactive_effects().is_empty(), "reported once");
    let read = ctx.call_handler("read", &[]).unwrap_err().to_string();
    assert!(read.contains("no label"), "a reader sees the failure: {read}");
    ctx.call_handler("fix", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("label"), Some(json!("v2")));
}

#[test]
fn a_cycle_names_the_computeds_it_runs_through() {
    let mut ctx = ScriptContext::new("@test/computed-cycle", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
loop = false
a = computed(function() return loop and b or 1 end)
b = computed(function() return a + 1 end)
function close() loop = true end
"#,
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("b"), Some(json!(2)));
    ctx.call_handler("close", &[]).unwrap();
    let errors: Vec<String> = ctx
        .run_reactive_effects()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(
        errors
            .iter()
            .any(|error| error.contains("computed a reads itself through b -> a")),
        "{errors:?}"
    );
}

#[test]
fn assigning_to_a_computed_global_is_an_error() {
    let mut ctx = context(
        "@test/computed-write",
        r#"
total = computed(function() return 3 end)
function overwrite() total = 4 end
"#,
    );
    let error = ctx.call_handler("overwrite", &[]).unwrap_err().to_string();
    assert!(error.contains("cannot assign to total"), "{error}");
    assert_eq!(ctx.state().get("total"), Some(json!(3)));
}

#[test]
fn a_placeholder_replaced_by_a_computed_in_the_same_chunk_is_the_computed() {
    let ctx = context(
        "@test/computed-placeholder",
        r#"
filtered = {}
filtered = computed(function() return { 1, 2 } end)
"#,
    );
    assert_eq!(ctx.state().get("filtered"), Some(json!([1, 2])));
}

#[test]
fn a_recomputed_list_publishes_what_a_first_evaluation_would() {
    // Each step replaces rows, order or shape; the fresh context has no
    // earlier rows to reuse.
    let source = |needle: &str, renamed: u32, reversed: bool, nested: bool| {
        format!(
            r#"
needle, renamed, reversed, nested = "{needle}", {renamed}, {reversed}, {nested}
local rows = {{}}
for index = 1, 40 do
    rows[index] = {{ id = index, name = "app " .. index, running = index % 3 == 0, load = index / 8 }}
end
filtered = computed(function()
    local list = {{}}
    for index, row in rows do
        if needle == "" or string.find(row.name, needle, 1, true) then
            if index <= renamed then
                row = {{ id = row.id, name = "renamed " .. index, running = row.running, load = row.load }}
            end
            if nested then row = {{ id = row.id, tags = {{ "a", row.name }} }} end
            table.insert(list, reversed and 1 or #list + 1, row)
        end
    end
    return list
end)
function apply(n, r, back, deep) needle, renamed, reversed, nested = n, r, back, deep end
"#
        )
    };
    let mut ctx = context("@test/computed-list", &source("", 0, false, false));
    let mut previous = ctx.state().get("filtered").unwrap();
    for (needle, renamed, reversed, nested) in [
        ("1", 0, false, false),
        ("", 0, false, false),
        ("", 2, false, false),
        ("", 30, false, false),
        ("app 3", 0, false, false),
        ("", 0, true, false),
        ("no such app", 0, false, false),
        ("", 1, false, true),
        ("", 0, false, false),
    ] {
        ctx.call_handler("apply", &[json!(needle), json!(renamed), json!(reversed), json!(nested)])
            .unwrap();
        let published = ctx.state().get("filtered").unwrap();
        let fresh = context("@test/computed-list-fresh", &source(needle, renamed, reversed, nested));
        assert_eq!(
            Some(&published),
            fresh.state().get("filtered").as_ref(),
            "{needle:?} renamed {renamed} reversed {reversed} nested {nested}"
        );
        assert_ne!(published, previous);
        previous = published;
    }
}

#[test]
fn collection_edits_publish_atomic_immutable_snapshots_and_invalidate_computed_readers() {
    let mut ctx = context(
        "@test/collection",
        r#"
local seed = { { id = "a", amount = 2 } }
local list = mesh.collection(seed)
seed[1].amount = 999
local runs = 0
rows = computed(function() return list:values() end)
sum = computed(function()
    runs += 1
    local total = 0
    for _, row in list:values() do total += row.amount end
    return total
end)
function change()
    local before = list:values()
    list:append({id = "b", amount = 3})
    assert(sum == 5)
    list:move(2, 1)
    local saved
    list:edit(function(draft)
        saved = draft
        draft[1].amount = 8
    end)
    saved[1].amount = 10
    assert(before[1].amount == 2 and #before == 1)
    assert(not pcall(function() list:values()[1].amount = -1 end))
    assert(sum == 10)
end
function reset()
    assert(list:remove(1).id == "b")
    list:replace({{id = "c", amount = 4}})
    assert(sum == 4)
    local previous = runs
    list:edit(function() end)
    assert(sum == 4 and runs == previous)
end
"#,
    );
    assert_eq!(ctx.state().get("sum"), Some(json!(2)));
    ctx.call_handler("change", &[]).unwrap();
    assert_eq!(ctx.state().get("sum"), Some(json!(10)));
    assert_eq!(
        ctx.state().get("rows"),
        Some(json!([{"id":"b","amount":8},{"id":"a","amount":2}]))
    );
    ctx.call_handler("reset", &[]).unwrap();
    assert_eq!(ctx.state().get("rows"), Some(json!([{"id":"c","amount":4}])));
}

#[test]
fn collection_rejects_bad_data_failed_edits_and_stale_drafts() {
    let mut ctx = context(
        "@test/collection-errors",
        r#"
local list = mesh.collection({1, 2})
function check()
    assert(not pcall(function() list:replace({[2] = 4}) end))
    assert(not pcall(function() list:append(function() end) end))
    assert(not pcall(function() list:move(1, 3) end))
    assert(not pcall(function() list:edit(function(draft) draft[1] = draft end) end))
    assert(not pcall(function() list:edit(function(draft) draft[1] = 3; error("abort") end) end))
    assert(list:values()[1] == 1)
    assert(not pcall(function() list:edit(function(draft) list:append(3) end) end))
    assert(list:values()[3] == 3)
end
"#,
    );
    ctx.call_handler("check", &[]).unwrap();
}

#[test]
fn computed_recovers_after_transient_resource_limit() {
    let mut ctx = context(
        "@test/computed-transient-limit",
        r#"
local fail_once = true
local view = computed(function()
    if fail_once then
        fail_once = false
        while true do end
    end
    return "ok"
end)
function read_view()
    result = view()
end
"#,
    );
    let err = ctx.call_handler("read_view", &[]).unwrap_err();
    assert!(
        matches!(err, crate::ScriptError::ResourceLimit(_)),
        "expected ResourceLimit on first read, got: {err:?}"
    );
    ctx.call_handler("read_view", &[]).unwrap();
    assert_eq!(ctx.state().get("result"), Some(json!("ok")));
}

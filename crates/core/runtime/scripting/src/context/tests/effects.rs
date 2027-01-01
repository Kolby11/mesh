use super::common::audio_catalog;
use crate::ScriptContext;
use mesh_core_capability::CapabilitySet;
use mesh_core_elements::VariableStore;
use serde_json::json;

#[test]
fn effects_track_service_fields_and_skip_unrelated_changes() {
    let mut ctx = ScriptContext::new(
        "@test/effect-fields",
        CapabilitySet::from_ids(["service.audio.read"]),
    )
    .unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.apply_service_payload("audio", &json!({"percent": 10, "muted": false}));
    ctx.load_script(
        r#"
local audio = require("mesh.audio@>=1.0")
local runs = 0
telemetry = 0
observed = 0
effect(function(self)
    runs = runs + 1
    observed = audio.percent
    executions = runs
    owner = self.meta.instance_id
end)
function unrelated() telemetry = telemetry + 1 end
"#,
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("executions"), Some(json!(1)));
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("unrelated", &[]).unwrap();
    ctx.apply_service_payload("audio", &json!({"percent": 10, "muted": true}));
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("executions"), Some(json!(1)));
    ctx.apply_service_payload("audio", &json!({"percent": 20, "muted": true}));
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("executions"), Some(json!(2)));
    assert_eq!(ctx.state().get("observed"), Some(json!(20)));
}

#[test]
fn replacing_an_unread_table_leaves_effects_alone_but_in_place_edits_rerun_them() {
    let mut ctx = ScriptContext::new("@test/effect-tables", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
rows = { "a" }
filtered = {}
local alias = rows
local runs = 0
effect(function() runs = runs + 1; count = #alias; effect_runs = runs end)
function replace_other() filtered = { "x", "y" } end
function edit_in_place() alias[2] = "b" end
"#,
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("effect_runs"), Some(json!(1)));
    ctx.call_handler("replace_other", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(
        ctx.state().get("effect_runs"),
        Some(json!(1)),
        "a table global replaced elsewhere is not one the effect can hold"
    );
    ctx.call_handler("edit_in_place", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("effect_runs"), Some(json!(2)));
    assert_eq!(ctx.state().get("count"), Some(json!(2)));
}

#[test]
fn effects_settle_dependencies_without_running_independent_effects() {
    let mut ctx = ScriptContext::new("@test/effect-state", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
left = 1
right = 2
local a, b = 0, 0
effect(function() derived = left * 2; a = a + 1; left_runs = a end)
effect(function() shown = derived + 1 end)
effect(function() other = right * 3; b = b + 1; right_runs = b end)
function update() left = 3 end
"#,
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("update", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("shown"), Some(json!(7)));
    assert_eq!(ctx.state().get("left_runs"), Some(json!(2)));
    assert_eq!(ctx.state().get("right_runs"), Some(json!(1)));
}

#[test]
fn effects_cleanup_before_rerun_and_cancel_exactly_once() {
    let mut ctx = ScriptContext::new("@test/effect-cleanup", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
value = 1
cleaned = ""
local handle = effect(function()
    local captured = value
    return function() cleaned = cleaned .. tostring(captured) end
end)
function update() value = 2 end
function stop() first_cancel = handle:cancel(); second_cancel = handle:cancel() end
"#,
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("update", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("cleaned"), Some(json!("1")));
    ctx.call_handler("stop", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("cleaned"), Some(json!("12")));
    assert_eq!(ctx.state().get("first_cancel"), Some(json!(true)));
    assert_eq!(ctx.state().get("second_cancel"), Some(json!(false)));
}

#[test]
fn failed_effect_retains_dependencies_and_does_not_stop_other_effects() {
    let mut ctx = ScriptContext::new("@test/effect-failure", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
fail = true
effect(function() if fail then error("local effect failure") end; recovered = true end)
effect(function() independent = "ready" end)
function recover() fail = false end
"#,
    )
    .unwrap();
    assert_eq!(ctx.run_reactive_effects().len(), 1);
    assert_eq!(ctx.state().get("independent"), Some(json!("ready")));
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("recover", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("recovered"), Some(json!(true)));
}

#[test]
fn effect_cleanup_runs_on_source_reload_and_unmount() {
    let mut ctx = ScriptContext::new("@test/effect-lifetime", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
cleaned = 0
effect(function() return function() cleaned = cleaned + 1 end end)
"#,
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.load_script("effect(function() return function() cleaned = cleaned + 10 end end)")
        .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("cleaned"), Some(json!(1)));
    let _ = ctx.call_handler("unmount", &[]);
    assert_eq!(ctx.state().get("cleaned"), Some(json!(11)));
}

#[test]
fn equal_props_replacement_does_not_reset_optimistic_state() {
    let mut ctx = ScriptContext::new("@test/effect-equal-props", CapabilitySet::default()).unwrap();
    ctx.state_mut().set("props", json!({"step": 5}));
    ctx.load_script(
        r#"
level = 50
local runs = 0
effect(function() local _ = props and props.step; runs = runs + 1; executions = runs; level = 50 end)
function scroll() level = level - 5 end
"#,
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("scroll", &[]).unwrap();
    ctx.state_mut().set("props", json!({"step": 5.0}));
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("level"), Some(json!(45)));
    assert_eq!(ctx.state().get("executions"), Some(json!(1)));
    ctx.state_mut().set("props", json!({"step": 10}));
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("executions"), Some(json!(2)));
}

#[test]
fn self_cancel_runs_returned_cleanup_once() {
    let mut ctx = ScriptContext::new("@test/effect-self-cancel", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
cleaned = 0
local handle
handle = effect(function()
    handle:cancel()
    return function() cleaned = cleaned + 1 end
end)
"#,
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("cleaned"), Some(json!(1)));
    assert!(!ctx.has_reactive_effects());
}

#[test]
fn compiled_legacy_render_emits_a_migration_diagnostic() {
    let mut ctx = ScriptContext::new("@test/legacy-render", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
__mesh_template_expressions = {}
function render() error("legacy hook must not run") end
"#,
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    let diagnostics = ctx.drain_diagnostics();
    assert!(diagnostics.iter().any(|diagnostic| diagnostic.category
        == crate::ScriptDiagnosticCategory::Lifecycle
        && diagnostic.reason.contains("effect(fn)")));
}

#[test]
fn bundled_media_views_follow_position_and_reconcile_unacknowledged_seeks() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("modules/interfaces/media/module.json")).unwrap(),
    )
    .unwrap();
    let contract = mesh_core_service::contract::parse_interface_contract(
        "mesh.media",
        "1.0",
        &manifest["mesh"]["interface"]["contract"],
    )
    .unwrap();
    for (path, field) in [
        ("modules/frontend/glass-widgets/src/components/media-card.mesh", "position_text"),
        ("modules/frontend/glass-bar/src/components/music-panel.mesh", "elapsed"),
    ] {
        let source = std::fs::read_to_string(root.join(path)).unwrap();
        let script = source
            .split_once("<script lang=\"luau\">")
            .unwrap()
            .1
            .split_once("</script>")
            .unwrap()
            .0;
        let mut ctx = ScriptContext::new(
            path,
            CapabilitySet::from_ids(["service.media.read", "service.media.control", "locale.read"]),
        )
        .unwrap();
        let mut catalog = mesh_core_service::InterfaceCatalog::default();
        catalog.register_contract(contract.clone());
        ctx.set_interface_catalog(catalog);
        let mut libraries = crate::LuauLibraries::default();
        libraries.insert("@mesh/media", &root.join("modules/frontend/media/lib"));
        libraries.insert(
            "@mesh/overlay-kit",
            &root.join("modules/frontend/overlay-kit/lib"),
        );
        ctx.set_luau_libraries(libraries);
        ctx.seed_context_global("surface", json!({"edge": "top"}))
            .unwrap();
        let mut media = json!({"available":true,"playback_state":"playing","player":"test",
            "title":"Track","artist":"Artist","album":"Album","position":42,
            "length":200,"updated_at":0});
        ctx.apply_service_payload("media", &media);
        ctx.load_script(script).unwrap();
        assert!(ctx.run_reactive_effects().is_empty(), "{path}");
        assert_eq!(ctx.state().get(field), Some(json!("00:42")), "{path}");
        if field == "elapsed" {
            assert_eq!(ctx.state().get("total"), Some(json!("03:20")));
        }
        if field == "position_text" {
            ctx.call_handler("onSeekStart", &[]).unwrap();
            ctx.call_handler("onSeek", &[json!(100)]).unwrap();
            ctx.call_handler("onSeekRelease", &[json!(100)]).unwrap();
        }
        media["playback_state"] = json!("paused");
        media["position"] = json!(7);
        ctx.apply_service_payload("media", &media);
        assert!(ctx.run_reactive_effects().is_empty());
        let errors =
            ctx.run_due_tasks(std::time::Instant::now() + std::time::Duration::from_secs(3));
        assert!(errors.is_empty(), "{path}: {errors:?}");
        assert_eq!(ctx.state().get(field), Some(json!("00:07")), "{path}");
    }
}

#[test]
fn frontend_scripts_can_truncate_titles_on_character_boundaries() {
    let mut ctx = ScriptContext::new("@test/utf8-truncate", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
local text = "ééééé"
cut = string.sub(text, 1, (utf8.offset(text, 3) or 3) - 1)
count = utf8.len(text)
"#,
    )
    .unwrap();
    assert_eq!(ctx.state().get("cut"), Some(json!("éé")));
    assert_eq!(ctx.state().get("count"), Some(json!(5)));
}

#[test]
fn advanced_settings_reconciles_pending_edits_by_request_and_profile() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let source = std::fs::read_to_string(root.join("modules/frontend/settings/src/components/advanced-page.mesh")).unwrap();
    let script = source.split_once("<script lang=\"luau\">").unwrap().1.split_once("</script>").unwrap().0;
    let prefix = r#"
local completions = {}
local serial = 0
local function send(...)
    serial = serial + 1
    local id = serial
    return { await = function()
        while completions[id] == nil do task.sleep(1) end
        return completions[id]
    end }
end
local mock_packages = { active_profile = "first", set_module_enabled = send, set_provider = send }
local mock_settings = { set_prop = send, unset_prop = send }
local function require(name)
    if name == "mesh.packages" then return mock_packages end
    if name == "mesh.settings" then return mock_settings end
    return {}
end
local function import(...) return function(key) return key end end
"#;
    let suffix = r#"
function complete(id, status)
    completions[id] = { status = status, result = { ok = status == "ok" } }
end
function inspect_pending()
    pending_module = pending_module_enabled["@test/module"] ~= nil
    local count = 0
    for _ in pairs(pending_props) do count = count + 1 end
    pending_prop_count = count
    notice = module_notice
end
function switch_profile()
    mock_packages.active_profile = "second"
    optimistic_revision = optimistic_revision + 1
end
"#;
    let mut ctx = ScriptContext::new("@test/advanced", CapabilitySet::default()).unwrap();
    ctx.load_script(&format!("{prefix}\n{script}\n{suffix}")).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("onModuleToggle", &[json!("@test/module"), json!(true)]).unwrap();
    ctx.call_handler("onModuleToggle", &[json!("@test/module"), json!(false)]).unwrap();
    ctx.call_handler("complete", &[json!(1), json!("ok")]).unwrap();
    assert!(ctx.run_due_tasks(std::time::Instant::now() + std::time::Duration::from_millis(20)).is_empty());
    ctx.call_handler("inspect_pending", &[]).unwrap();
    assert_eq!(ctx.state().get("pending_module"), Some(json!(true)));
    ctx.call_handler("complete", &[json!(2), json!("error")]).unwrap();
    assert!(ctx.run_due_tasks(std::time::Instant::now() + std::time::Duration::from_millis(40)).is_empty());
    ctx.call_handler("inspect_pending", &[]).unwrap();
    assert_eq!(ctx.state().get("pending_module"), Some(json!(false)));
    assert_eq!(ctx.state().get("notice"), Some(json!("advanced.update_failed")));
    ctx.call_handler("onPropToggle", &[json!("@test/module"), json!("enabled"), json!(false), json!("")]).unwrap();
    ctx.call_handler("complete", &[json!(3), json!("ok")]).unwrap();
    assert!(ctx.run_due_tasks(std::time::Instant::now() + std::time::Duration::from_millis(50)).is_empty());
    ctx.call_handler("inspect_pending", &[]).unwrap();
    assert_eq!(ctx.state().get("pending_prop_count"), Some(json!(0)));
    ctx.call_handler("onPropToggle", &[json!("@test/module"), json!("enabled"), json!(false), json!("")]).unwrap();
    ctx.call_handler("switch_profile", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("inspect_pending", &[]).unwrap();
    assert_eq!(ctx.state().get("pending_prop_count"), Some(json!(0)));
    ctx.call_handler("complete", &[json!(4), json!("error")]).unwrap();
    assert!(ctx.run_due_tasks(std::time::Instant::now() + std::time::Duration::from_millis(60)).is_empty());
    ctx.call_handler("inspect_pending", &[]).unwrap();
    assert_eq!(ctx.state().get("notice"), Some(json!("")));
}

#[test]
fn rerunning_filter_releases_its_previous_record_snapshot() {
    let mut ctx = ScriptContext::new("@test/filter-effect", CapabilitySet::default()).unwrap();
    ctx.compile_and_execute_component(
        r#"
        local catalog = {}
        for i = 1, 40 do catalog[i] = { title = "Item " .. i } end
        narrowed = false
        rows = {}
        effect(function()
            local visible = {}
            for i, row in catalog do
                if not narrowed or i % 2 == 0 then table.insert(visible, row) end
            end
            rows = visible
        end)
        function narrow() narrowed = true end
        "#,
        &[],
        &["rows".into()],
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    let expression = mesh_core_expression::compile_expression("rows").unwrap();
    let (rendered, _) = ctx.evaluate_template_iterable(&expression, None).unwrap();
    assert_eq!(rendered[39]["title"], "Item 40");
    assert!(ctx.template_expression_cache_contains("rows"));
    drop(rendered);
    let last = ctx.state().get_ref("rows").unwrap()[39]["title"]
        .as_str()
        .unwrap()
        .as_ptr();
    ctx.call_handler("narrow", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    let rows = ctx.state().get_ref("rows").unwrap().as_array().unwrap();
    assert_eq!(rows.len(), 20);
    assert_eq!(rows[19]["title"].as_str().unwrap().as_ptr(), last);
}

fn table_effect_context(script: &str) -> ScriptContext {
    let mut ctx = ScriptContext::new("@test/effect-table-writes", CapabilitySet::default()).unwrap();
    ctx.load_script(script).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx
}

fn bump(ctx: &mut ScriptContext) {
    ctx.call_handler("bump", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
}

#[test]
fn effects_rerun_when_another_effect_reassigns_a_table_they_read() {
    let mut ctx = table_effect_context(
        r#"
source = 1
rows = { "a" }
effect(function() shown = table.concat(rows, ",") end)
effect(function()
    local next_rows = {}
    for index = 1, source do next_rows[index] = "r" .. index end
    rows = next_rows
end)
function bump() source = source + 1 end
"#,
    );
    assert_eq!(ctx.state().get("shown"), Some(json!("r1")));
    bump(&mut ctx);
    assert_eq!(ctx.state().get("shown"), Some(json!("r1,r2")));
}

#[test]
fn effects_rerun_when_a_later_flush_reassigns_a_table_they_read() {
    let mut ctx = table_effect_context(
        r#"
source = 1
rows = { "a" }
effect(function()
    local next_rows = {}
    for index = 1, source do next_rows[index] = "r" .. index end
    rows = next_rows
end)
effect(function() shown = table.concat(rows, ",") end)
function bump() source = source + 1 end
function replace() rows = { "x", "y" } end
"#,
    );
    assert_eq!(ctx.state().get("shown"), Some(json!("r1")));
    bump(&mut ctx);
    assert_eq!(ctx.state().get("shown"), Some(json!("r1,r2")));
    ctx.call_handler("replace", &[]).unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("shown"), Some(json!("x,y")));
}

#[test]
fn effects_rerun_when_a_table_they_read_is_reassigned_inside_a_helper() {
    let mut ctx = table_effect_context(
        r#"
source = 1
view = { label = "one", inner = { count = 1 } }
local function describe() return view.label .. ":" .. view.inner.count end
effect(function() view = { label = "n" .. source, inner = { count = source } } end)
effect(function() shown = describe() end)
function bump() source = source + 1 end
"#,
    );
    assert_eq!(ctx.state().get("shown"), Some(json!("n1:1")));
    bump(&mut ctx);
    assert_eq!(ctx.state().get("shown"), Some(json!("n2:2")));
}

#[test]
fn effects_rerun_when_another_effect_edits_a_table_they_read_in_place() {
    let mut ctx = table_effect_context(
        r#"
source = 1
view = { label = "one", inner = { count = 1 }, list = {} }
effect(function()
    shown = view.label .. ":" .. view.inner.count .. ":" .. #view.list
end)
effect(function()
    view.label = "n" .. source
    view.inner.count = source
    table.insert(view.list, source)
end)
function bump() source = source + 1 end
"#,
    );
    assert_eq!(ctx.state().get("shown"), Some(json!("n1:1:1")));
    bump(&mut ctx);
    assert_eq!(ctx.state().get("shown"), Some(json!("n2:2:2")));
}

#[test]
fn effects_see_a_table_global_first_assigned_by_another_effect() {
    let mut ctx = table_effect_context(
        r#"
source = 1
effect(function() shown = rows and #rows or -1 end)
effect(function() rows = table.create(source, "r") end)
function bump() source = source + 1 end
"#,
    );
    assert_eq!(ctx.state().get("shown"), Some(json!(1)));
    bump(&mut ctx);
    assert_eq!(ctx.state().get("shown"), Some(json!(2)));
}

#[test]
fn effects_that_rewrite_each_others_tables_stop_after_the_settle_limit() {
    let mut ctx = ScriptContext::new("@test/effect-table-loop", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
left = { 0 }
right = { 0 }
runs = 0
effect(function() runs = runs + 1; left = { right[1] + 1 } end)
effect(function() right = { left[1] + 1 } end)
"#,
    )
    .unwrap();
    let errors = ctx.run_reactive_effects();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].to_string().contains("did not settle"));
    assert_eq!(ctx.state().get("runs"), Some(json!(8)));
}

#[test]
fn an_effect_that_replaces_the_table_it_reads_does_not_rerun_itself() {
    let mut ctx = table_effect_context(
        r#"
source = 1
log = {}
local runs = 0
effect(function()
    runs = runs + 1
    local next_log = table.clone(log)
    table.insert(next_log, source)
    log = next_log
    effect_runs = runs
end)
function bump() source = source + 1 end
"#,
    );
    assert_eq!(ctx.state().get("effect_runs"), Some(json!(1)));
    bump(&mut ctx);
    assert_eq!(ctx.state().get("effect_runs"), Some(json!(2)));
    assert_eq!(ctx.state().get("log"), Some(json!([1, 2])));
}

#[test]
fn table_globals_return_to_the_environment_after_an_effect_reads_or_fails() {
    let mut ctx =
        ScriptContext::new("@test/effect-table-restore", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
source = 1
rows = { 1, 2 }
other = { "x" }
untouched = { "y" }
effect(function()
    local total = 0
    for _ = 1, 3 do total += rows[1] end
    shown = total
    if source > 1 then error("boom") end
    other = { "z" }
end)
function bump() source = source + 1 end
function probe()
    probed = #rows .. other[1] .. untouched[1]
end
"#,
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx.call_handler("bump", &[]).unwrap();
    assert_eq!(ctx.run_reactive_effects().len(), 1);
    ctx.call_handler("probe", &[]).unwrap();
    assert_eq!(ctx.state().get("probed"), Some(json!("2zy")));
    assert_eq!(ctx.state().get("shown"), Some(json!(3)));
}

/// Per-run cost of a forced effect in a component with many compound
/// globals: 32 small tables beside 16 top-level functions. `fixed` reads one
/// scalar; `table_reads` reads a table global by name 300 times per run.
#[test]
#[ignore = "release-only effect run profile"]
fn compound_global_effect_run_profile() {
    const RUNS: usize = 2_000;
    let mut globals = String::new();
    for index in 0..32 {
        if index < 16 {
            globals.push_str(&format!("function handler_{index}() return {index} end\n"));
        }
        globals.push_str(&format!("table_{index} = {{ {index}, \"v{index}\" }}\n"));
    }
    for (shape, body) in [
        ("fixed", "out = source * 2"),
        (
            "table_reads",
            "local total = 0 for index = 1, 300 do total += table_3[1] + index end out = total + source",
        ),
    ] {
        let mut ctx = table_effect_context(&format!(
            "source = 0\nout = 0\n{globals}effect(function() {body} end)\nfunction bump() source = source + 1 end\n"
        ));
        for round in 0..5 {
            let started = std::time::Instant::now();
            for _ in 0..RUNS {
                bump(&mut ctx);
            }
            let per_run = started.elapsed().as_secs_f64() * 1e6 / RUNS as f64;
            eprintln!(
                "MESH_PERF compound_global_effect {shape} round {round}: {per_run:.2} us/run"
            );
        }
    }
}

/// A payload the host publishes, stored as the frontend runtime stores it:
/// once for the interface proxy and once in the state under the service name.
fn publish_media(ctx: &mut ScriptContext, position: u32) {
    let payload = std::sync::Arc::new(json!({"title": "Track", "position": position}));
    let fingerprint = u64::from(position);
    ctx.apply_shared_service_payload_with_generation("media", &payload, fingerprint, None, 0);
    ctx.state_mut()
        .set_shared_value_with_fingerprint("media", &payload, fingerprint, true);
}

fn media_effect_context(script: &str) -> ScriptContext {
    let mut catalog = mesh_core_service::InterfaceCatalog::default();
    catalog.register_contract(
        mesh_core_service::contract::parse_interface_contract(
            "mesh.media",
            "1.0",
            &json!({"state": {"title": "string", "position": "float"}}),
        )
        .unwrap(),
    );
    let mut ctx = ScriptContext::new(
        "@test/effect-order",
        CapabilitySet::from_ids(["service.media.read"]),
    )
    .unwrap();
    ctx.set_interface_catalog(catalog);
    publish_media(&mut ctx, 1);
    ctx.load_script_with_interface_imports(
        script,
        &[crate::ScriptInterfaceImport {
            alias: "media".into(),
            interface: "mesh.media".into(),
            version: None,
        }],
    )
    .unwrap();
    assert!(ctx.run_reactive_effects().is_empty());
    ctx
}

#[test]
fn a_service_update_reruns_the_same_effects_whatever_their_order() {
    let title = "effect(function() title_runs += 1; title = media.title end)\n";
    let props =
        "effect(function() props_runs += 1; local width = props and props.card_width end)\n";
    let position = "effect(function() position_runs += 1; position = media.position end)\n";
    for order in [
        [title, props, position],
        [props, title, position],
        [props, position, title],
        [position, title, props],
    ] {
        let mut ctx = media_effect_context(&format!(
            "local media = require(\"mesh.media\")\n\
             title_runs, props_runs, position_runs = 0, 0, 0\n{}",
            order.concat()
        ));
        for update in 2..4 {
            publish_media(&mut ctx, update);
            assert!(ctx.run_reactive_effects().is_empty());
            assert_eq!(ctx.state().get("position"), Some(json!(update)));
        }
        for (name, runs) in [("title_runs", 1), ("props_runs", 1), ("position_runs", 3)] {
            assert_eq!(
                ctx.state().get(name),
                Some(json!(runs)),
                "{name} in {order:?}"
            );
        }
    }
}

#[test]
fn a_table_named_like_a_service_reruns_effects_only_for_script_writes() {
    let mut ctx = media_effect_context(
        r#"
media = { favourite = "a" }
runs = 0
effect(function() runs += 1; favourite = media.favourite end)
function replace() media = { favourite = "b" } end
function edit() media.favourite = "c" end
"#,
    );
    publish_media(&mut ctx, 2);
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(ctx.state().get("runs"), Some(json!(1)));
    for (handler, favourite, runs) in [("replace", "b", 2), ("edit", "c", 3)] {
        ctx.call_handler(handler, &[]).unwrap();
        assert!(ctx.run_reactive_effects().is_empty());
        assert_eq!(ctx.state().get("favourite"), Some(json!(favourite)));
        assert_eq!(ctx.state().get("runs"), Some(json!(runs)), "{handler}");
    }
}

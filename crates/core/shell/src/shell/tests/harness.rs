use super::common::settings_env_lock;
use crate::shell::harness::{ComponentHarness, ElementQuery, MountOptions, run_module_tests};
use std::path::{Path, PathBuf};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}

#[test]
fn shipped_volume_widget_tests_pass() {
    let _lock = settings_env_lock();
    let root = repository();
    let reports = run_module_tests(
        &root.join("config/module.json"),
        &root.join("modules/frontend/volume-widget"),
        "@mesh/volume-widget",
        None,
    );
    assert_eq!(reports.len(), 1, "{reports:#?}");
    let report = &reports[0];
    assert_eq!(report.error, None);
    assert!(report.outcomes.len() >= 5, "{:#?}", report.outcomes);
    for outcome in &report.outcomes {
        assert!(outcome.passed, "{}: {:?}", outcome.name, outcome.message);
    }
    let measured = report
        .outcomes
        .iter()
        .flat_map(|outcome| &outcome.measurements)
        .find(|measurement| measurement.label == "level change")
        .expect("the level-change measurement is reported");
    assert_eq!(measured.runs, 10);
    assert!(measured.visits.min > 0.0, "{measured:#?}");
}

#[test]
fn a_failed_expectation_reports_the_test_line() {
    let _lock = settings_env_lock();
    let root = repository();
    let module = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(module.path().join("tests")).unwrap();
    std::fs::write(
        module.path().join("tests/fails.test.luau"),
        "local test = require(\"mesh.test\")\n\
         test(\"wrong level\", function(h)\n\
         \x20   local ui = h.mount({ services = { [\"mesh.audio\"] = { percent = 42 } } })\n\
         \x20   h.expect(ui:find({ ref = \"volumeButton\" }).name).contains(\"99\")\n\
         end)\n\
         test(\"unknown element\", function(h)\n\
         \x20   h.mount():find({ ref = \"nope\" })\n\
         end)\n",
    )
    .unwrap();
    let reports = run_module_tests(
        &root.join("config/module.json"),
        module.path(),
        "@mesh/volume-widget",
        None,
    );
    let outcomes = &reports[0].outcomes;
    assert!(!outcomes[0].passed);
    let message = outcomes[0].message.as_deref().unwrap();
    assert!(message.starts_with("tests/fails.test.luau:4:"), "{message}");
    assert!(message.contains("to contain \"99\""), "{message}");
    let message = outcomes[1].message.as_deref().unwrap();
    assert!(
        message.contains("no element matches { ref = \"nope\" }"),
        "{message}"
    );
}

#[test]
fn stand_in_calls_still_pass_the_capability_check() {
    let _lock = settings_env_lock();
    let root = repository();
    let mut harness = ComponentHarness::mount(
        &root.join("config/module.json"),
        &root.join("modules/frontend/volume-widget"),
        "@mesh/volume-widget",
        &MountOptions::default(),
    )
    .unwrap();
    let mut state = serde_json::Map::new();
    state.insert("percent".into(), serde_json::json!(30));
    harness.set_service_state("mesh.audio", state).unwrap();
    let button = harness
        .query_all(&ElementQuery {
            reference: Some("volumeButton".into()),
            ..ElementQuery::default()
        })
        .pop()
        .unwrap();
    harness
        .act(&button.key, "click", serde_json::json!([]))
        .unwrap();
    let calls = harness.calls();
    assert_eq!(calls.len(), 1, "{calls:#?}");
    assert_eq!(calls[0].source_module_id, "@mesh/volume-widget");
    assert_eq!(
        calls[0].payload,
        serde_json::json!({"device_id": "default", "muted": true})
    );
}

#[test]
fn a_copy_of_an_installed_module_is_not_tested_against_the_original() {
    let _lock = settings_env_lock();
    let root = repository();
    let copy = tempfile::tempdir().unwrap();
    std::fs::copy(
        root.join("modules/frontend/volume-widget/module.json"),
        copy.path().join("module.json"),
    )
    .unwrap();
    let error = ComponentHarness::mount(
        &root.join("config/module.json"),
        copy.path(),
        "@mesh/volume-widget",
        &MountOptions::default(),
    )
    .err()
    .expect("a copy the graph does not install is refused");
    let message = error.to_string();
    assert!(message.contains("would not be the ones tested"), "{message}");
    assert!(message.contains("MESH_MODULE_GRAPH_PATH"), "{message}");
}

#[test]
fn a_mount_scale_multiplies_the_painted_frame() {
    let _lock = settings_env_lock();
    let root = repository();
    let shot = |scale: Option<f32>| {
        ComponentHarness::mount(
            &root.join("config/module.json"),
            &root.join("modules/frontend/volume-widget"),
            "@mesh/volume-widget",
            &MountOptions {
                scale,
                ..MountOptions::default()
            },
        )
        .unwrap()
        .screenshot(None)
        .unwrap()
    };
    let (one, two) = (shot(None), shot(Some(2.0)));
    assert_eq!((two.width, two.height), (one.width * 2, one.height * 2));
}

/// Run `source` as the one test file of the shipped module `name`.
fn run_inline_tests(name: &str, source: &str) {
    let _lock = settings_env_lock();
    let root = repository();
    let module = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(module.path().join("tests")).unwrap();
    std::fs::write(module.path().join("tests/inline.test.luau"), source).unwrap();
    let module_id = mesh_core_module::manifest::load_canonical_manifest(
        &root.join("modules/frontend").join(name),
    )
    .map(|m| m.manifest.package.id)
    .unwrap_or_else(|_| format!("@mesh/{name}"));
    let reports = run_module_tests(
        &root.join("config/module.json"),
        module.path(),
        &module_id,
        None,
    );
    assert_eq!(reports[0].error, None);
    assert!(!reports[0].outcomes.is_empty());
    for outcome in &reports[0].outcomes {
        assert!(outcome.passed, "{}: {:?}", outcome.name, outcome.message);
    }
}

/// The rack takes its columns from `surface.work_area`, which the first
/// render's safe-area pass recomputes.
#[test]
fn a_mount_keeps_its_work_area_once_the_surface_reserves_space() {
    let _lock = settings_env_lock();
    let root = repository();
    let reports = run_module_tests(
        &root.join("config/module.json"),
        &root.join("modules/frontend/tapedeck-shelf"),
        "@tapedeck/shelf",
        Some("a short output gets a second column"),
    );
    let outcomes = reports
        .iter()
        .flat_map(|report| &report.outcomes)
        .collect::<Vec<_>>();
    assert_eq!(outcomes.len(), 1, "{reports:#?}");
    assert!(outcomes[0].passed, "{:?}", outcomes[0].message);
}

#[test]
fn a_full_output_root_fills_the_output_and_takes_keys() {
    run_inline_tests(
        "draftboard-table",
        r#"local test = require("mesh.test")
test("the mat ignores the space other surfaces reserve", function(h)
    local ui = h.mount({ props = { part = "mat" }, output = { width = 1280, height = 720 }, safe_area = { top = 40 } })
    local mat = ui:find({ ref = "dbMatRoot" }).rect
    h.expect({ mat.width, mat.height }).equals({ 1280, 720 })
end)
test("a typed note is kept over a remount", function(h)
    local ui = h.mount({ props = { part = "mat" } })
    ui:find({ ref = "dbJot" }):type("Buy tape")
    ui:press("Enter")
    h.expect(ui:all({ class = "db-jot" })).count(1)
    ui = h.remount()
    h.expect(ui:all({ class = "db-jot" })).count(1)
    h.expect(ui:text()).contains("Buy tape")
    ui = h.mount({ props = { part = "mat" } })
    h.expect(ui:all({ class = "db-jot" })).count(0)
end)
"#,
    );
}

#[test]
fn elements_with_reused_styles_are_found_by_class() {
    run_inline_tests(
        "draftboard-table",
        r#"local test = require("mesh.test")
test("the day ruler keeps its classes with every service publishing", function(h)
    local ui = h.mount({ props = { part = "ruler-top" }, services = {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 0 } },
        },
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.media"] = { title = "Blue Monday", artist = "New Order", player = "mpv", playback_state = "paused", position = 60, length = 240 },
        ["mesh.notifications"] = { notifications = {
            { id = 7, app_name = "Mail", summary = "Lunch at noon", body = "Bring the drawings" },
        } },
    } })
    h.advance(600)
    h.expect(ui:find({ class = "dt-day" }).classes).contains("dt-day")
end)
"#,
    );
}

#[test]
fn clicking_a_native_switch_fires_its_change_handler() {
    run_inline_tests(
        "dnd-widget",
        r#"local test = require("mesh.test")
test("the switch asks for do not disturb", function(h)
    local ui = h.mount({ props = { panel = true }, services = { ["mesh.notifications"] = { dnd = false } } })
    h.advance(600)
    ui:find({ ref = "dndButton" }):tap()
    ui:find({ class = "dnd-switch" }):click()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_dnd")
    h.expect(calls[1].args.enabled).equals(true)
    h.service("mesh.notifications", { available = false })
    ui:find({ class = "dnd-switch" }):click()
    h.expect(ui:calls("mesh.notifications")).count(1)
end)
"#,
    );
}

#[test]
fn a_full_output_root_leaves_the_reserved_space_free() {
    run_inline_tests(
        "monitor-identify",
        r#"local test = require("mesh.test")
test("the overlay covers the output less the reserved edges", function(h)
    local ui = h.mount({
        output = { width = 1280, height = 720 },
        safe_area = { top = 40, left = 60 },
    })
    local root = ui:find({ class = "identify", hidden = true }).rect
    h.expect({ root.width, root.height }).equals({ 1220, 680 })
end)
"#,
    );
}

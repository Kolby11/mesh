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

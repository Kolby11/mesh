//! A running root whose `module.json` gains an interface and its capability
//! while its source starts using them, as a merge or a pull writes them: in
//! any order, with the shell's reload checks running in between.

use super::common::*;
use super::graph::composition_switch_fixture;
use super::*;
use mesh_core_module::ModuleHealthState;

const ROOT: &str = "@test/first#default";
const MODULE: &str = "@test/first";

fn mounted_shell(dir: &Path) -> Shell {
    composition_switch_fixture(dir);
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    shell
}

fn write_source(dir: &Path) {
    // Reload checks compare modification times.
    std::thread::sleep(Duration::from_millis(20));
    fs::write(
        dir.join("modules/first/main.mesh"),
        r#"<script lang="luau">
local packages = require("mesh.packages")
function installed() return "profiles " .. #(packages.profiles or {}) end
</script>
<template><box><text>{installed()}</text></box></template>"#,
    )
    .unwrap();
}

fn write_manifest(dir: &Path) {
    fs::write(
        dir.join("modules/first/module.json"),
        serde_json::json!({
            "name": MODULE, "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "ui", "entry": "main.mesh",
                "uses": {"interfaces": {"mesh.packages": ">=1.0"},
                         "capabilities": ["service.packages.read"]},
                "surface": {"role": "layer", "width": 200, "height": 40}}
        })
        .to_string(),
    )
    .unwrap();
}

fn write_approval(dir: &Path) {
    let path = dir.join("module.json");
    let mut graph: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    graph["mesh"]["capabilityApprovals"] =
        serde_json::json!({MODULE: ["service.packages.read"]});
    fs::write(&path, graph.to_string()).unwrap();
}

/// One turn of what the watcher asks for after a write: the source reload
/// check, then a graph reconcile carried to its commit or rejection.
fn reload_turn(shell: &mut Shell) {
    shell.next_frontend_reload_check = Instant::now();
    shell.reload_frontend_components_if_changed().unwrap();
    let mut requests = shell.reconcile_installed_graph();
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.profile_transition_pending() {
        requests.extend(shell.poll_pending_resource_preparation());
        shell.drain_requests(&mut requests).unwrap();
        assert!(Instant::now() < deadline, "the reconcile did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
    shell.drain_requests(&mut requests).unwrap();
    shell.next_frontend_reload_check = Instant::now();
    shell.reload_frontend_components_if_changed().unwrap();
}

fn root_text(shell: &mut Shell) -> Option<String> {
    let mut requests = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: ROOT.into(),
        })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    for _ in 0..4 {
        shell.render_components().unwrap();
        shell
            .presentation_engine
            .testing_set_surface_configured(ROOT, true);
    }
    let component = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == ROOT)?;
    let tree = component.component.last_widget_tree()?;
    tree.children
        .first()
        .and_then(|root| root.children.first())
        .and_then(|node| node.attributes.get(mesh_core_elements::Prop::Content))
        .cloned()
}

/// The shell a fresh start would give: the new source running with its
/// grant, and nothing reported against the module.
fn assert_settled(shell: &mut Shell) {
    assert_eq!(root_text(shell).as_deref(), Some("profiles 2"));
    let issues = shell
        .diagnostics
        .active_issues()
        .into_iter()
        .map(|issue| format!("{}: {}", issue.issue_code, issue.message))
        .collect::<Vec<_>>();
    assert!(issues.is_empty(), "issues left behind: {issues:#?}");
    assert!(
        shell.effective_capabilities[MODULE]
            .granted_ids()
            .any(|id| id == "service.packages.read")
    );
    let module = &shell.modules[MODULE];
    assert_eq!(
        module.health().state,
        ModuleHealthState::Healthy,
        "{:?} {:?}",
        module.state,
        module.health()
    );
    let root = shell
        .components
        .iter()
        .position(|runtime| runtime.surface_id == ROOT)
        .unwrap();
    assert!(!shell.component_is_quarantined(root));
}

fn check_order(steps: &[fn(&Path)]) {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_shell(dir.path());
    assert_eq!(root_text(&mut shell).as_deref(), Some("Shell"));
    for step in steps {
        step(dir.path());
        reload_turn(&mut shell);
    }
    assert_settled(&mut shell);
}

#[test]
fn a_manifest_that_gains_an_interface_reloads_with_its_source_written_together() {
    check_order(&[|dir| {
        write_approval(dir);
        write_manifest(dir);
        write_source(dir);
    }]);
}

#[test]
fn source_written_before_its_manifest_settles_once_the_manifest_arrives() {
    check_order(&[write_source, write_manifest, write_approval]);
    check_order(&[write_source, write_approval, write_manifest]);
}

#[test]
fn a_manifest_written_before_its_approval_settles_once_the_approval_arrives() {
    check_order(&[write_manifest, write_source, write_approval]);
    check_order(&[write_manifest, write_approval, write_source]);
}

#[test]
fn an_approval_written_first_settles_once_manifest_and_source_arrive() {
    check_order(&[write_approval, write_source, write_manifest]);
    check_order(&[write_approval, write_manifest, write_source]);
}

fn issue_codes(shell: &Shell) -> Vec<String> {
    shell
        .diagnostics
        .active_issues()
        .into_iter()
        .map(|issue| issue.issue_code)
        .collect()
}

#[test]
fn an_unapproved_capability_is_reported_and_leaves_the_running_module_alone() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_shell(dir.path());
    assert_eq!(root_text(&mut shell).as_deref(), Some("Shell"));
    let state = shell.modules[MODULE].state;
    let health = shell.modules[MODULE].health();

    write_manifest(dir.path());
    write_source(dir.path());
    for _ in 0..2 {
        reload_turn(&mut shell);
        let codes = issue_codes(&shell);
        for code in [
            "lifecycle:@test/first:capability_resolution_failed",
            "lifecycle:@mesh/shell:profile_switch_rejected",
        ] {
            assert!(codes.iter().any(|issue| issue == code), "{code} in {codes:?}");
        }
        assert!(
            !shell
                .effective_capabilities
                .get(MODULE)
                .is_some_and(|granted| granted
                    .granted_ids()
                    .any(|id| id == "service.packages.read")),
            "an unapproved capability is not granted"
        );
        assert_eq!(shell.modules[MODULE].state, state);
        assert_eq!(shell.modules[MODULE].health(), health);
        assert_eq!(root_text(&mut shell).as_deref(), Some("Shell"));
    }

    write_approval(dir.path());
    reload_turn(&mut shell);
    assert_settled(&mut shell);
}

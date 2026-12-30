use super::common::*;
use super::*;
use mesh_core_surface_policy::outputs::OutputGeometry;
use std::fs;

/// The owner's desk: two 4K monitors sharing a top edge, the laptop below the
/// left one.
fn owner_outputs() -> Vec<OutputGeometry> {
    vec![
        OutputGeometry::new("DP-1", 6580, -373, 3840, 2160),
        OutputGeometry::new("DP-2", 10420, -373, 3840, 2160),
        OutputGeometry::new("eDP-2", 7108, 1865, 2880, 1800),
    ]
}

fn ui_module(modules: &Path, name: &str, surface: serde_json::Value) {
    let dir = modules.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("module.json"),
        serde_json::json!({
            "name": format!("@test/{name}"), "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "ui", "entry": "main.mesh",
                "uses": {"capabilities": ["shell.surface"]},
                "surface": surface}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        dir.join("main.mesh"),
        "<template><box><text>Root</text></box></template>",
    )
    .unwrap();
}

/// A composition with a wallpaper, a top bar, a bottom dock and an on-demand
/// launcher, and a profile carrying `profile_settings` and `roots`.
fn fixture(dir: &Path, profile_settings: serde_json::Value, roots: serde_json::Value) {
    let modules = dir.join("modules");
    let theme = modules.join("theme");
    fs::create_dir_all(&theme).unwrap();
    fs::write(
        theme.join("module.json"),
        serde_json::json!({
            "name": "@test/theme", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "theme", "provides": {"themes": [{
                "id": "fixture", "label": "Fixture", "modes": {"default": "theme.css"},
                "default_mode": "default"
            }]}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(theme.join("theme.css"), ":root { --color-background: #123456; }").unwrap();
    ui_module(
        &modules,
        "wall",
        serde_json::json!({"anchor": "top", "layer": "background", "visible_on_start": true}),
    );
    ui_module(
        &modules,
        "bar",
        serde_json::json!({"anchor": "top", "layer": "top", "visible_on_start": true}),
    );
    ui_module(
        &modules,
        "dock",
        serde_json::json!({"anchor": "bottom", "layer": "top", "visible_on_start": true}),
    );
    ui_module(
        &modules,
        "launcher",
        serde_json::json!({"anchor": "top", "layer": "overlay", "visible_on_start": false}),
    );
    let desk = modules.join("desk");
    fs::create_dir_all(&desk).unwrap();
    fs::write(
        desk.join("module.json"),
        serde_json::json!({
            "name": "@test/desk", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "composition", "compose": {
                "resources": {"theme": "@test/theme"},
                "roots": {
                    "@test/wall#default": {"module": "@test/wall"},
                    "@test/bar#default": {"module": "@test/bar"},
                    "@test/dock#default": {"module": "@test/dock"},
                    "@test/launcher#default": {"module": "@test/launcher"}
                }
            }}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        dir.join("module.json"),
        serde_json::json!({"mesh": {
            "schemaVersion": 1, "modulesDir": "modules", "modules": {
                "@test/theme": {"kind": "theme", "path": "theme"},
                "@test/wall": {"kind": "ui", "path": "wall"},
                "@test/bar": {"kind": "ui", "path": "bar"},
                "@test/dock": {"kind": "ui", "path": "dock"},
                "@test/launcher": {"kind": "ui", "path": "launcher"},
                "@test/desk": {"kind": "composition", "path": "desk"}
            }
        }})
        .to_string(),
    )
    .unwrap();
    fs::create_dir_all(dir.join("profiles")).unwrap();
    fs::write(
        dir.join("profiles/desk.json"),
        serde_json::json!({
            "schemaVersion": 3, "revision": 1,
            "from": {"module": "@test/desk"},
            "roots": roots,
            "settings": profile_settings
        })
        .to_string(),
    )
    .unwrap();
    fs::write(dir.join("active-profile"), "desk\n").unwrap();
}

fn mounted_shell(outputs: Vec<OutputGeometry>) -> Shell {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.presentation_engine.testing_set_outputs(outputs);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    requests.extend(shell.reconcile_output_placement());
    shell.drain_requests(&mut requests).unwrap();
    shell
}

/// Each surface id with its assigned output, sorted.
fn placements(shell: &Shell) -> Vec<(String, Option<String>)> {
    let mut placed = shell
        .components
        .iter()
        .map(|runtime| (runtime.surface_id.clone(), runtime.output.clone()))
        .collect::<Vec<_>>();
    placed.sort();
    placed
}

fn placed(entries: &[(&str, &str)]) -> Vec<(String, Option<String>)> {
    let mut placed = entries
        .iter()
        .map(|(surface, output)| (surface.to_string(), Some(output.to_string())))
        .collect::<Vec<_>>();
    placed.sort();
    placed
}

fn reconcile(shell: &mut Shell) {
    let mut requests = shell.reconcile_output_placement();
    shell.drain_requests(&mut requests).unwrap();
}

fn configured_output(shell: &Shell, surface_id: &str) -> Option<String> {
    shell
        .presentation_engine
        .testing_surface_configs()
        .into_iter()
        .find(|(id, _)| id == surface_id)
        .unwrap_or_else(|| panic!("{surface_id} was never configured"))
        .1
        .output
}

fn render_until_configured(shell: &mut Shell) {
    for _ in 0..4 {
        shell.render_components().unwrap();
        for runtime in &shell.components {
            shell
                .presentation_engine
                .testing_set_surface_configured(&runtime.surface_id, true);
        }
    }
}

#[test]
fn split_places_each_edge_on_its_output_and_the_wallpaper_everywhere() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(dir.path(), serde_json::json!({}), serde_json::json!({}));
    let mut shell = mounted_shell(owner_outputs());

    // Primary unset and no output holds the origin: DP-1, first in order.
    assert_eq!(
        placements(&shell),
        placed(&[
            ("@test/bar#default", "DP-1"),
            ("@test/dock#default", "eDP-2"),
            ("@test/launcher#default", "DP-1"),
            ("@test/wall#default", "DP-1"),
            ("@test/wall#default@DP-2", "DP-2"),
            ("@test/wall#default@eDP-2", "eDP-2"),
        ])
    );
    let extra = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == "@test/wall#default@DP-2")
        .unwrap();
    assert_eq!(extra.output_root.as_deref(), Some("@test/wall#default"));
    assert_eq!(extra.component.id(), "@test/wall");

    render_until_configured(&mut shell);
    for (surface, output) in [
        ("@test/bar#default", "DP-1"),
        ("@test/dock#default", "eDP-2"),
        ("@test/wall#default@eDP-2", "eDP-2"),
    ] {
        assert_eq!(configured_output(&shell, surface).as_deref(), Some(output));
    }
}

#[test]
fn an_unchanged_key_does_no_work() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(dir.path(), serde_json::json!({}), serde_json::json!({}));
    let mut shell = mounted_shell(owner_outputs());
    let before = placements(&shell);
    for _ in 0..3 {
        assert!(shell.reconcile_output_placement().is_empty());
    }
    assert_eq!(placements(&shell), before);
}

#[test]
fn a_primary_among_tied_outputs_takes_the_top_edge() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(
        dir.path(),
        serde_json::json!({"shell": {"outputs": {"primary": "DP-2"}}}),
        serde_json::json!({}),
    );
    let shell = mounted_shell(owner_outputs());
    assert_eq!(
        placements(&shell),
        placed(&[
            ("@test/bar#default", "DP-2"),
            ("@test/dock#default", "eDP-2"),
            ("@test/launcher#default", "DP-2"),
            ("@test/wall#default", "DP-2"),
            ("@test/wall#default@DP-1", "DP-1"),
            ("@test/wall#default@eDP-2", "eDP-2"),
        ])
    );
}

#[test]
fn primary_mode_keeps_roots_on_the_primary_and_wallpapers_everywhere() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(
        dir.path(),
        serde_json::json!({"shell": {"outputs": {"mode": "primary", "primary": "eDP-2"}}}),
        serde_json::json!({}),
    );
    let shell = mounted_shell(owner_outputs());
    assert_eq!(
        placements(&shell),
        placed(&[
            ("@test/bar#default", "eDP-2"),
            ("@test/dock#default", "eDP-2"),
            ("@test/launcher#default", "eDP-2"),
            ("@test/wall#default", "eDP-2"),
            ("@test/wall#default@DP-1", "DP-1"),
            ("@test/wall#default@DP-2", "DP-2"),
        ])
    );
}

#[test]
fn every_mode_mounts_an_instance_per_output_that_shows_with_its_root() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(
        dir.path(),
        serde_json::json!({"shell": {"outputs": {"mode": "every"}}}),
        serde_json::json!({"@test/launcher#default": {"surface": {"output": "every"}}}),
    );
    let mut shell = mounted_shell(owner_outputs());
    assert_eq!(shell.components.len(), 12);
    let visible = |shell: &Shell, surface: &str| {
        shell
            .core
            .surfaces
            .get(surface)
            .is_some_and(|state| state.visible)
    };
    assert!(visible(&shell, "@test/bar#default@DP-2"));
    assert!(!visible(&shell, "@test/launcher#default@eDP-2"));

    let mut requests = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@test/launcher".into(),
        })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    for surface in [
        "@test/launcher#default",
        "@test/launcher#default@DP-2",
        "@test/launcher#default@eDP-2",
    ] {
        assert!(visible(&shell, surface), "{surface} did not show with its root");
    }
    // A module id still names the root alone.
    assert_eq!(
        shell.resolve_root_surface_id("@test/launcher".into()),
        "@test/launcher#default"
    );
}

fn output_of(shell: &Shell, surface: &str) -> Option<String> {
    shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == surface)
        .and_then(|runtime| runtime.output.clone())
}

fn launcher_instances(shell: &Shell) -> Vec<String> {
    shell
        .components
        .iter()
        .filter(|runtime| runtime.surface_id.starts_with("@test/launcher"))
        .map(|runtime| runtime.surface_id.to_string())
        .collect()
}

#[test]
fn an_on_demand_root_has_one_instance_on_the_active_output_in_every_mode() {
    let lock = settings_env_lock();
    for mode in ["split", "primary", "every"] {
        let dir = tempfile::tempdir().unwrap();
        let _settings = isolated_settings_file_locked(dir.path(), &lock);
        fixture(
            dir.path(),
            serde_json::json!({"shell": {"outputs": {"mode": mode}}}),
            serde_json::json!({}),
        );
        let mut shell = mounted_shell(owner_outputs());
        assert_eq!(launcher_instances(&shell), ["@test/launcher#default"], "{mode}");
        assert_eq!(
            output_of(&shell, "@test/launcher#default").as_deref(),
            Some("DP-1"),
            "{mode}: no active output falls back to the primary"
        );

        shell.presentation_engine.testing_set_input_output(Some("DP-2"));
        reconcile(&mut shell);
        assert_eq!(
            output_of(&shell, "@test/launcher#default").as_deref(),
            Some("DP-2"),
            "{mode}"
        );
        assert_eq!(launcher_instances(&shell), ["@test/launcher#default"], "{mode}");
        // Persistent chrome does not follow the user.
        if mode == "split" {
            assert_eq!(output_of(&shell, "@test/dock#default").as_deref(), Some("eDP-2"));
        }
    }
}

#[test]
fn an_open_on_demand_root_stays_put_and_the_next_opening_follows_the_user() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(dir.path(), serde_json::json!({}), serde_json::json!({}));
    let mut shell = mounted_shell(owner_outputs());
    let launcher = "@test/launcher#default";
    shell.presentation_engine.testing_set_input_output(Some("eDP-2"));
    reconcile(&mut shell);
    let mut requests = shell
        .apply_request(CoreRequest::ShowSurface { surface_id: "@test/launcher".into() })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    assert_eq!(output_of(&shell, launcher).as_deref(), Some("eDP-2"));

    shell.presentation_engine.testing_set_input_output(Some("DP-2"));
    reconcile(&mut shell);
    assert_eq!(
        output_of(&shell, launcher).as_deref(),
        Some("eDP-2"),
        "a shown surface must not jump when the pointer leaves"
    );

    let mut requests = shell
        .apply_request(CoreRequest::HideSurface { surface_id: "@test/launcher".into() })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    // Let the exit transition, if any, finish.
    if let Some(state) = shell.core.surfaces.get_mut(launcher) {
        state.closing_until = state.closing_until.map(|_| {
            std::time::Instant::now() - std::time::Duration::from_millis(1)
        });
    }
    let mut completed = shell.complete_due_surface_transitions().unwrap();
    shell.drain_requests(&mut completed).unwrap();
    reconcile(&mut shell);
    assert_eq!(output_of(&shell, launcher).as_deref(), Some("DP-2"));
}

#[test]
fn an_unplugged_active_output_falls_back_to_the_primary() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(dir.path(), serde_json::json!({}), serde_json::json!({}));
    let mut shell = mounted_shell(owner_outputs());
    shell.presentation_engine.testing_set_input_output(Some("DP-2"));
    reconcile(&mut shell);
    assert_eq!(output_of(&shell, "@test/launcher#default").as_deref(), Some("DP-2"));
    let remaining = owner_outputs().into_iter().filter(|o| o.name != "DP-2").collect();
    shell.presentation_engine.testing_set_outputs(remaining);
    reconcile(&mut shell);
    assert_eq!(output_of(&shell, "@test/launcher#default").as_deref(), Some("DP-1"));
}

#[test]
fn a_pinned_on_demand_root_ignores_the_active_output() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(
        dir.path(),
        serde_json::json!({}),
        serde_json::json!({"@test/launcher#default": {"surface": {"output": "eDP-2"}}}),
    );
    let mut shell = mounted_shell(owner_outputs());
    shell.presentation_engine.testing_set_input_output(Some("DP-2"));
    reconcile(&mut shell);
    assert_eq!(output_of(&shell, "@test/launcher#default").as_deref(), Some("eDP-2"));
}

#[test]
fn an_every_override_on_demand_root_has_one_instance_per_output() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(
        dir.path(),
        serde_json::json!({}),
        serde_json::json!({"@test/launcher#default": {"surface": {"output": "every"}}}),
    );
    let shell = mounted_shell(owner_outputs());
    assert_eq!(launcher_instances(&shell).len(), 3);
    assert_eq!(
        output_of(&shell, "@test/launcher#default").as_deref(),
        Some("DP-1")
    );
}

#[test]
fn a_hidden_every_output_root_keeps_its_instances_when_the_active_output_changes() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(
        dir.path(),
        serde_json::json!({}),
        serde_json::json!({"@test/launcher#default": {"surface": {"output": "every"}}}),
    );
    let mut shell = mounted_shell(owner_outputs());
    render_until_configured(&mut shell);
    let launcher = |shell: &Shell| {
        placements(shell)
            .into_iter()
            .filter(|(surface, _)| surface.starts_with("@test/launcher"))
            .collect::<Vec<_>>()
    };
    let before = launcher(&shell);
    let destroyed = shell.presentation_engine.testing_destroyed_surfaces().len();
    for active in ["DP-2", "eDP-2", "DP-1"] {
        shell.presentation_engine.testing_set_input_output(Some(active));
        reconcile(&mut shell);
        assert_eq!(launcher(&shell), before, "active output {active}");
    }
    assert_eq!(
        shell.presentation_engine.testing_destroyed_surfaces().len(),
        destroyed,
        "following the user must not retire or recreate an instance"
    );
}

#[test]
fn a_settings_reload_keeps_the_profile_layer_while_the_profile_cannot_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(
        dir.path(),
        serde_json::json!({"shell": {"outputs": {"mode": "every"}}}),
        serde_json::json!({}),
    );
    let mut shell = mounted_shell(owner_outputs());
    let before = placements(&shell);
    assert_eq!(shell.settings.outputs.mode, mesh_core_config::OutputMode::Every);
    let reload = |shell: &mut Shell| {
        shell.next_shell_settings_reload_check = std::time::Instant::now();
        let mut requests = shell.reload_locale_if_settings_changed().unwrap();
        shell.drain_requests(&mut requests).unwrap();
        reconcile(shell);
    };

    let profile_path = dir.path().join("profiles/desk.json");
    let profile = fs::read_to_string(&profile_path).unwrap();
    fs::write(&profile_path, &profile[..profile.len() / 2]).unwrap();
    fs::write(
        dir.path().join("settings.json"),
        r#"{"revision":1,"shell":{"tooltip":{"delay_ms":350}}}"#,
    )
    .unwrap();
    shell.settings_watch.modified_at = None;
    reload(&mut shell);
    assert_eq!(
        shell.settings.outputs.mode,
        mesh_core_config::OutputMode::Every,
        "an unreadable profile must not be resolved as no profile"
    );
    assert_eq!(placements(&shell), before);
    assert_eq!(shell.settings_watch.modified_at, None, "the reload stays eligible for retry");

    fs::write(&profile_path, profile).unwrap();
    reload(&mut shell);
    assert_eq!(shell.settings.tooltip.delay_ms, 350);
    assert_eq!(shell.settings.outputs.mode, mesh_core_config::OutputMode::Every);
    assert_eq!(placements(&shell), before);
}

#[test]
fn moving_a_dock_does_not_wait_for_the_old_outputs_frame() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(dir.path(), serde_json::json!({}), serde_json::json!({}));
    let mut shell = mounted_shell(owner_outputs());
    render_until_configured(&mut shell);
    let dock = "@test/dock#default";
    assert_eq!(configured_output(&shell, dock).as_deref(), Some("eDP-2"));
    shell
        .presentation_engine
        .testing_set_surface_frame_pending(dock, true);
    let mut outputs = owner_outputs();
    outputs[2] = OutputGeometry::new("eDP-2", 7108, -2173, 2880, 1800);
    shell.presentation_engine.testing_set_outputs(outputs);
    reconcile(&mut shell);
    render_until_configured(&mut shell);
    assert_eq!(configured_output(&shell, dock).as_deref(), Some("DP-1"));
}

#[test]
fn rearranging_outputs_keeps_every_instance_of_a_root_shown_on_all_of_them() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(
        dir.path(),
        serde_json::json!({"shell": {"outputs": {"mode": "every"}}}),
        serde_json::json!({}),
    );
    let mut shell = mounted_shell(owner_outputs());
    render_until_configured(&mut shell);
    let before = placements(&shell);
    let destroyed = shell.presentation_engine.testing_destroyed_surfaces().len();
    assert_eq!(output_of(&shell, "@test/dock#default").as_deref(), Some("eDP-2"));

    // Lifting the laptop above the monitors gives the bottom edge to DP-1.
    let mut outputs = owner_outputs();
    outputs[2] = OutputGeometry::new("eDP-2", 7108, -2173, 2880, 1800);
    shell.presentation_engine.testing_set_outputs(outputs);
    reconcile(&mut shell);
    render_until_configured(&mut shell);
    assert_eq!(placements(&shell), before);
    assert_eq!(
        shell.presentation_engine.testing_destroyed_surfaces().len(),
        destroyed,
        "no instance changes output, so no surface is recreated"
    );

    // Leaving `every` puts the dock's own instance on the edge's owner.
    let mut requests = shell
        .apply_request(CoreRequest::SetOutputPreference {
            key: "mode".into(),
            value: Some("split".into()),
            scope: Some("profile".into()),
        })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    for _ in 0..8 {
        reconcile(&mut shell);
        shell.render_components().unwrap();
        if shell.output_instances_of("@test/dock#default").is_empty() {
            break;
        }
    }
    assert_eq!(shell.settings.outputs.mode.as_str(), "split");
    assert_eq!(output_of(&shell, "@test/dock#default").as_deref(), Some("DP-1"));
    assert!(shell.output_instances_of("@test/dock#default").is_empty());
}

#[test]
fn hotplug_and_rearrangement_move_and_mount_instances() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(dir.path(), serde_json::json!({}), serde_json::json!({}));
    let mut shell = mounted_shell(owner_outputs());
    render_until_configured(&mut shell);

    // Unplug DP-2 and lift the laptop above the monitors: the bottom edge is
    // now DP-1's.
    shell.presentation_engine.testing_set_outputs(vec![
        OutputGeometry::new("DP-1", 6580, -373, 3840, 2160),
        OutputGeometry::new("eDP-2", 7108, -2173, 2880, 1800),
    ]);
    reconcile(&mut shell);
    assert_eq!(
        placements(&shell),
        placed(&[
            ("@test/bar#default", "eDP-2"),
            ("@test/dock#default", "DP-1"),
            ("@test/launcher#default", "DP-1"),
            ("@test/wall#default", "DP-1"),
            ("@test/wall#default@eDP-2", "eDP-2"),
        ])
    );
    render_until_configured(&mut shell);
    assert_eq!(
        configured_output(&shell, "@test/dock#default").as_deref(),
        Some("DP-1"),
        "the moved dock must be configured on its new output"
    );
    assert!(
        shell
            .presentation_engine
            .testing_destroyed_surfaces()
            .iter()
            .any(|surface| surface == "@test/wall#default@DP-2"),
        "the unplugged output's wallpaper instance was not retired"
    );

    // Plug a third output back in.
    let mut outputs = owner_outputs();
    outputs.push(OutputGeometry::new("HDMI-A-1", 0, 0, 1920, 1080));
    shell.presentation_engine.testing_set_outputs(outputs);
    reconcile(&mut shell);
    // HDMI-A-1 holds the origin, so it is primary now and owns the left edge.
    // The wallpaper's own instance stays on DP-1; only the new outputs mount one.
    assert_eq!(
        placements(&shell),
        placed(&[
            ("@test/bar#default", "DP-1"),
            ("@test/dock#default", "eDP-2"),
            ("@test/launcher#default", "HDMI-A-1"),
            ("@test/wall#default", "DP-1"),
            ("@test/wall#default@DP-2", "DP-2"),
            ("@test/wall#default@HDMI-A-1", "HDMI-A-1"),
            ("@test/wall#default@eDP-2", "eDP-2"),
        ])
    );
    assert!(
        !shell
            .presentation_engine
            .testing_destroyed_surfaces()
            .iter()
            .any(|surface| surface == "@test/wall#default"),
        "plugging in a new primary recreated the wallpaper on a connected output"
    );
}

#[test]
fn a_root_override_pins_it_and_a_missing_connector_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(
        dir.path(),
        serde_json::json!({"@test/dock#default": {"surface": {"output": "HDMI-A-1"}}}),
        serde_json::json!({"@test/bar#default": {"surface": {"output": "DP-2"}}}),
    );
    let shell = mounted_shell(owner_outputs());
    let output_of = |surface: &str| {
        shell
            .components
            .iter()
            .find(|runtime| runtime.surface_id == surface)
            .and_then(|runtime| runtime.output.clone())
    };
    assert_eq!(output_of("@test/bar#default").as_deref(), Some("DP-2"));
    assert_eq!(
        output_of("@test/dock#default").as_deref(),
        Some("eDP-2"),
        "a missing connector follows the mode"
    );
    assert!(
        shell
            .diagnostics
            .snapshot()
            .iter()
            .flat_map(|module| module.instances.iter())
            .flat_map(|instance| instance.issues.iter())
            .any(|issue| issue.issue_code == "surface_output_missing"
                && issue.instance_id == "@test/dock#default"
                && issue.active),
        "surface_output_missing was not reported"
    );
}

#[test]
fn no_outputs_leaves_placement_to_the_compositor() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(dir.path(), serde_json::json!({}), serde_json::json!({}));
    let shell = mounted_shell(Vec::new());
    assert_eq!(shell.components.len(), 4);
    assert!(shell.components.iter().all(|runtime| runtime.output.is_none()));
}

#[test]
fn the_output_preference_writes_the_profile_and_replaces_surfaces() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(dir.path(), serde_json::json!({}), serde_json::json!({}));
    let mut shell = mounted_shell(owner_outputs());
    assert_eq!(shell.components.len(), 6);

    let mut requests = shell
        .apply_request(CoreRequest::SetOutputPreference {
            key: "mode".into(),
            value: Some("every".into()),
            scope: Some("profile".into()),
        })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    for _ in 0..8 {
        reconcile(&mut shell);
        shell.render_components().unwrap();
        if shell.components.len() == 10 {
            break;
        }
    }
    assert_eq!(shell.settings.outputs.mode.as_str(), "every");
    assert_eq!(shell.components.len(), 10, "{:?}", placements(&shell));
    let profile: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("profiles/desk.json")).unwrap())
            .unwrap();
    assert_eq!(profile["settings"]["shell"]["outputs"]["mode"], "every");

    assert!(
        shell
            .apply_request(CoreRequest::SetOutputPreference {
                key: "mode".into(),
                value: Some("sideways".into()),
                scope: Some("global".into()),
            })
            .is_err(),
        "an unknown mode is rejected"
    );
}

#[test]
fn the_authentication_agent_switch_writes_the_shared_settings() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(dir.path(), serde_json::json!({}), serde_json::json!({}));
    let mut shell = mounted_shell(owner_outputs());
    assert!(shell.settings.auth_agent.enabled, "on by default");

    let mut requests = shell
        .apply_request(CoreRequest::SetAuthAgentEnabled { enabled: false })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    assert!(!shell.settings.auth_agent.enabled);
    let shared: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("settings.json")).unwrap())
            .unwrap();
    assert_eq!(shared["shell"]["auth_agent"]["enabled"], false);
}

#[test]
fn per_output_safe_areas_are_isolated_and_published_to_components_and_settings() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(dir.path(), serde_json::json!({}), serde_json::json!({}));
    // Give the bar on DP-1 and the dock on eDP-2 distinct exclusive heights,
    // and let the wallpaper expose its output's `surface.safe_area` /
    // `surface.work_area` through rendered text so we observe live reseeding.
    // Omit unapproved `shell.surface` capability requests so these `@test/*`
    // modules initialize their Luau runtimes cleanly.
    for (name, surface) in [
        ("bar", serde_json::json!({"anchor": "top", "layer": "top", "visible_on_start": true})),
        ("dock", serde_json::json!({"anchor": "bottom", "layer": "top", "visible_on_start": true})),
        ("wall", serde_json::json!({"anchor": "top", "layer": "background", "visible_on_start": true})),
    ] {
        fs::write(
            dir.path().join(format!("modules/{name}/module.json")),
            serde_json::json!({
                "name": format!("@test/{name}"), "version": "1.0.0",
                "mesh": {"apiVersion": "0.1", "kind": "ui", "entry": "main.mesh",
                    "surface": surface}
            })
            .to_string(),
        )
        .unwrap();
    }
    fs::write(
        dir.path().join("modules/bar/main.mesh"),
        r#"<template><box class="bar"><text>Bar</text></box></template>
<style>.bar { width: 100%; height: 48px; }</style>"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("modules/dock/main.mesh"),
        r#"<template><box class="dock"><text>Dock</text></box></template>
<style>.dock { width: 100%; height: 72px; }</style>"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("modules/wall/main.mesh"),
        r#"<template><box class="wall"><text>{summary()}</text></box></template>
<script lang="luau">
function summary()
  local sa = surface.safe_area
  local wa = surface.work_area
  local w = wa and wa.width or 0
  local h = wa and wa.height or 0
  return string.format("%s:%d,%d,%d,%d:%dx%d", surface.output or "", sa.top, sa.right, sa.bottom, sa.left, w, h)
end
</script>
<style>.wall { width: 100%; height: 100%; exclusive-zone: ignore; }</style>"#,
    )
    .unwrap();

    let mut shell = mounted_shell(owner_outputs());
    render_until_configured(&mut shell);
    reconcile(&mut shell);
    render_until_configured(&mut shell);

    // DP-1 has the 48px top bar; eDP-2 has the 72px bottom dock; DP-2 has none.
    assert_eq!(
        shell.output_placement.safe_area("DP-1"),
        mesh_core_surface_policy::SafeAreaInsets {
            top: 48,
            right: 0,
            bottom: 0,
            left: 0,
        }
    );
    assert_eq!(
        shell.output_placement.safe_area("DP-2"),
        mesh_core_surface_policy::SafeAreaInsets::default()
    );
    assert_eq!(
        shell.output_placement.safe_area("eDP-2"),
        mesh_core_surface_policy::SafeAreaInsets {
            top: 0,
            right: 0,
            bottom: 72,
            left: 0,
        }
    );

    let connected = shell.latest_service_state["mesh.settings"].state["outputs"]["connected"]
        .as_array()
        .expect("mesh.settings publishes outputs.connected");
    let find_output = |name: &str| {
        connected
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap_or_else(|| panic!("missing output {name} in {connected:?}"))
    };
    let dp1 = find_output("DP-1");
    assert_eq!(dp1["safe_area"], serde_json::json!({"top": 48, "right": 0, "bottom": 0, "left": 0}));
    assert_eq!(dp1["work_area"], serde_json::json!({"width": 3840, "height": 2160 - 48}));
    let dp2 = find_output("DP-2");
    assert_eq!(dp2["safe_area"], serde_json::json!({"top": 0, "right": 0, "bottom": 0, "left": 0}));
    assert_eq!(dp2["work_area"], serde_json::json!({"width": 3840, "height": 2160}));
    let edp2 = find_output("eDP-2");
    assert_eq!(edp2["safe_area"], serde_json::json!({"top": 0, "right": 0, "bottom": 72, "left": 0}));
    assert_eq!(edp2["work_area"], serde_json::json!({"width": 2880, "height": 1800 - 72}));

    // Verify each wallpaper instance's script read its own output's safe_area & work_area.
    fn collect_text(node: &mesh_core_elements::WidgetNode, out: &mut String) {
        if let Some(text) = node.attributes.text(mesh_core_elements::Prop::Content) {
            out.push_str(text);
        }
        for child in &node.children {
            collect_text(child, out);
        }
    }
    let wall_text = |shell: &Shell, surface_id: &str| -> String {
        let runtime = shell
            .components
            .iter()
            .find(|r| r.surface_id == surface_id)
            .unwrap();
        let tree = runtime.component.last_widget_tree().unwrap();
        let mut out = String::new();
        collect_text(tree, &mut out);
        out
    };
    assert!(wall_text(&shell, "@test/wall#default").contains("DP-1:48,0,0,0:3840x2112"));
    assert!(wall_text(&shell, "@test/wall#default@DP-2").contains("DP-2:0,0,0,0:3840x2160"));
    assert!(wall_text(&shell, "@test/wall#default@eDP-2").contains("eDP-2:0,0,72,0:2880x1728"));

    let published_top = |shell: &Shell| {
        shell.latest_service_state["mesh.settings"].state["outputs"]["connected"]
            .as_array()
            .and_then(|outputs| outputs.iter().find(|output| output["name"] == "DP-1"))
            .map(|output| output["safe_area"]["top"].clone())
            .unwrap()
    };
    // A handoff keeps the published insets until it ends, while the
    // components already read the live ones.
    shell.profile_handoff = Some(crate::shell::profile::ProfileHandoff::retiring_only(
        "@test/bar#default",
    ));
    reconcile(&mut shell);
    assert_eq!(shell.output_placement.safe_area("DP-1").top, 0);
    assert_eq!(published_top(&shell), 48);
    shell.profile_handoff = None;

    // Hiding the bar clears DP-1's safe area without touching eDP-2's.
    let mut requests = shell
        .apply_request(CoreRequest::HideSurface {
            surface_id: "@test/bar".into(),
        })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    if let Some(state) = shell.core.surfaces.get_mut("@test/bar#default") {
        state.closing_until = state
            .closing_until
            .map(|_| std::time::Instant::now() - std::time::Duration::from_millis(1));
    }
    let mut completed = shell.complete_due_surface_transitions().unwrap();
    shell.drain_requests(&mut completed).unwrap();
    reconcile(&mut shell);
    render_until_configured(&mut shell);
    assert_eq!(
        shell.output_placement.safe_area("DP-1"),
        mesh_core_surface_policy::SafeAreaInsets::default()
    );
    assert_eq!(
        shell.output_placement.safe_area("eDP-2").bottom,
        72,
        "hiding a bar on DP-1 must not affect eDP-2's safe area"
    );
    assert_eq!(published_top(&shell), 0);
    assert!(wall_text(&shell, "@test/wall#default").contains("DP-1:0,0,0,0:3840x2160"));
}

// cargo test -p mesh-core-shell --release --lib -- output_placement_turn_cost --ignored --nocapture
#[test]
#[ignore = "release-only per-turn output placement benchmark"]
fn output_placement_turn_cost() {
    const TURNS: usize = 20_000;
    const SAMPLES: usize = 7;
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fixture(
        dir.path(),
        serde_json::json!({"shell": {"outputs": {"mode": "every"}}}),
        serde_json::json!({}),
    );
    let mut shell = mounted_shell(owner_outputs());
    assert_eq!(shell.components.len(), 12);
    let mut per_turn = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let started = std::time::Instant::now();
        for _ in 0..TURNS {
            std::hint::black_box(shell.reconcile_output_placement());
        }
        per_turn.push(started.elapsed().as_nanos() as f64 / TURNS as f64);
    }
    per_turn.sort_by(f64::total_cmp);
    println!(
        "unchanged output placement, 12 surfaces on 3 outputs: median {:.0} ns/turn, range {:.0}-{:.0} ns over {SAMPLES} samples of {TURNS}",
        per_turn[SAMPLES / 2],
        per_turn[0],
        per_turn[SAMPLES - 1]
    );
}

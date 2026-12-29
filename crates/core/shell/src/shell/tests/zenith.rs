use super::common::*;
use super::*;

const ROOTS: [&str; 11] = [
    "@mesh/glass-wallpaper#default",
    "@mesh/zenith-frame#default",
    "@mesh/zenith-frame#top",
    "@mesh/zenith-frame#right",
    "@mesh/zenith-frame#bottom",
    "@mesh/zenith-bar#default",
    "@mesh/zenith-dashboard#default",
    "@mesh/zenith-session#default",
    "@mesh/glass-notifications#default",
    "@mesh/zenith-osd#default",
    "@mesh/settings#default",
];

fn with_zenith(check: impl FnOnce(&mut Shell)) {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let mut graph: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("config/module.json")).unwrap()).unwrap();
    graph["mesh"]["modulesDir"] =
        std::path::PathBuf::from("../".repeat(dir.path().ancestors().count() - 1))
            .join(root.strip_prefix("/").unwrap())
            .join("modules")
            .to_string_lossy()
            .into_owned()
            .into();
    std::fs::write(
        dir.path().join("module.json"),
        serde_json::to_vec(&graph).unwrap(),
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("profiles")).unwrap();
    std::fs::copy(
        root.join("config/profiles/zenith.json"),
        dir.path().join("profiles/zenith.json"),
    )
    .unwrap();
    std::fs::write(dir.path().join("active-profile"), "zenith\n").unwrap();
    let mut shell = Shell::new();
    // Real providers cannot start in a unit test; this covers resolution,
    // capability approval and mounting of the composition's roots.
    shell.replay = Some(super::super::replay_hooks::ReplayHarness {
        suppress_backends: true,
        driver: Box::new(|_| super::super::replay_hooks::ReplayStep { wake_at: None }),
        wake_at: None,
    });
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();

    check(&mut shell);
}

#[test]
fn zenith_profile_resolves_its_composition_and_mounts_every_root() {
    with_zenith(|shell| {
        for id in ROOTS {
            assert!(
                shell
                    .components
                    .iter()
                    .any(|runtime| runtime.surface_id == id),
                "{id} did not mount"
            );
        }
        let graph = shell.installed_module_graph.as_ref().unwrap();
        for module in [
            "@mesh/zenith-frame",
            "@mesh/zenith-bar",
            "@mesh/zenith-dashboard",
            "@mesh/zenith-session",
            "@mesh/zenith-osd",
        ] {
            assert!(
                graph.module(module).is_some_and(|module| module.enabled),
                "{module} is not enabled"
            );
        }
        let settings = &shell.settings_store;
        for edge in ["top", "right", "bottom"] {
            let namespace = settings.namespace(&format!("@mesh/zenith-frame#{edge}"));
            assert_eq!(namespace["surface"]["anchor"], edge, "{namespace}");
            assert_eq!(namespace["props"]["global"]["strip"], true, "{namespace}");
        }
    });
}

#[test]
fn zenith_hover_bridge_survives_transfer_and_reentry_then_dismisses() {
    use mesh_core_presentation::WindowEvent::{PointerLeave, PointerMove};
    const FRAME: &str = "@mesh/zenith-frame#top";
    const PANEL: &str = "@mesh/zenith-dashboard#default";
    with_zenith(|shell| {
        shell.presentation_engine.testing_report_configured_sizes();
        shell
            .presentation_engine
            .testing_set_output_logical_size(1, (1920, 1080));
        shell.render_components().unwrap();
        shell
            .presentation_engine
            .testing_set_surface_output(FRAME, 1, true);
        let motion = |id: &str, x, y| PointerMove {
            surface_id: id.into(),
            x,
            y,
        };
        let leave = |id: &str| PointerLeave {
            surface_id: id.into(),
        };
        let send = |shell: &mut Shell, events: Vec<_>| {
            for event in events {
                shell.presentation_engine.testing_push_event(event);
            }
            shell.dispatch_wayland().unwrap();
            shell.process_effects();
        };
        let width = shell
            .presentation_engine
            .surface_size_if_known(FRAME)
            .unwrap()
            .0;
        send(shell, vec![motion(FRAME, width as f32 * 0.5, 2.)]);
        assert!(
            shell.surface_is_effectively_visible(PANEL),
            "trigger width {width}"
        );
        shell.render_components().unwrap();
        shell
            .presentation_engine
            .testing_set_surface_output(PANEL, 1, true);
        assert!(shell.hover_bridge.is_some());
        send(shell, vec![leave(FRAME), motion(PANEL, 80., 3.)]);
        assert!(!shell.pending_popover_hides.contains_key(PANEL));
        send(shell, vec![motion(PANEL, 240., 55.), motion(PANEL, 320., 80.)]);
        assert!(!shell.pending_popover_hides.contains_key(PANEL));
        send(shell, vec![leave(PANEL)]);
        assert!(shell.pending_popover_hides.contains_key(PANEL));
        send(shell, vec![motion(PANEL, 140., 30.)]);
        assert!(!shell.pending_popover_hides.contains_key(PANEL));
        send(shell, vec![leave(PANEL)]);
        *shell.pending_popover_hides.get_mut(PANEL).unwrap() = std::time::Instant::now();
        shell.complete_due_surface_transitions().unwrap();
        let state = &shell.core.surfaces[PANEL];
        assert!(!state.visible || state.closing_until.is_some());
    });
}

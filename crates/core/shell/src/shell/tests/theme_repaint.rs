use super::common::*;
use super::*;
use mesh_core_elements::WidgetNode;

const SETTINGS: &str = "@mesh/settings";
const SIZE: (u32, u32) = (920, 700);

/// `..` once per component of `dir`: the root graph only takes a relative
/// `modulesDir`.
fn relative_to_root(dir: &Path) -> PathBuf {
    dir.canonicalize()
        .unwrap()
        .components()
        .skip(1)
        .map(|_| "..")
        .collect()
}

/// The shipped modules under a private root graph and settings file, so a
/// theme pick writes neither the repository's profiles nor the user's store.
fn shipped_shell(dir: &Path) -> (Shell, IsolatedSettings) {
    let isolated = isolated_settings_file(dir);
    let modules = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../modules");
    let root = fs::read_to_string(modules.join("../config/module.json")).unwrap();
    let mut root: serde_json::Value = serde_json::from_str(&root).unwrap();
    root["mesh"]["modulesDir"] = relative_to_root(dir)
        .join(modules.canonicalize().unwrap().strip_prefix("/").unwrap())
        .to_str()
        .unwrap()
        .into();
    fs::write(dir.join("module.json"), root.to_string()).unwrap();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.presentation_engine.testing_report_configured_sizes();
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    let graph = shell.load_installed_module_graph_cached().unwrap().clone();
    let mut requests = shell.activate_frontend_module(SETTINGS, &graph).unwrap();
    shell.drain_requests(&mut requests).unwrap();
    let surface = shell.surfaces.get_mut(SETTINGS).unwrap();
    (surface.width, surface.height) = SIZE;
    let mut requests = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: SETTINGS.into(),
        })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    (shell, isolated)
}

fn settings(shell: &mut Shell) -> &mut types::ComponentRuntime {
    shell
        .components
        .iter_mut()
        .find(|runtime| runtime.surface_id == SETTINGS)
        .unwrap()
}

fn frame(shell: &mut Shell) -> Vec<u8> {
    shell.render_components().unwrap();
    let canvas = settings(shell).parent.paint_buffer.as_ref().unwrap();
    canvas.as_raster().unwrap().data().to_vec()
}

/// Icon, glyph and image work still on a worker, which repaints its consumers
/// when it lands.
fn rasters_pending() -> bool {
    mesh_core_render::icon_resolution_jobs_pending()
        || mesh_core_render::icon_raster_jobs_pending()
        || mesh_core_render::glyph_raster_jobs_pending()
        || mesh_core_render::image_decode_jobs_pending()
}

/// Render until nothing asks for another frame.
fn settle(shell: &mut Shell) -> Vec<u8> {
    let mut last = frame(shell);
    for _ in 0..2000 {
        if !settings(shell).component.wants_render() && !rasters_pending() {
            return last;
        }
        if let Some(fade) = settings(shell).parent.appearance_fade.as_mut() {
            fade.rewind(std::time::Duration::from_millis(60));
        }
        std::thread::sleep(std::time::Duration::from_millis(4));
        last = frame(shell);
    }
    panic!("settings never settled");
}

/// Title, centre and highlight of every visible theme card.
fn theme_cards(shell: &mut Shell) -> Vec<(String, (f32, f32), bool)> {
    fn title(node: &WidgetNode) -> Option<String> {
        if has_class(node, "theme-title") {
            return node
                .attributes
                .get(mesh_core_elements::Prop::Content)
                .cloned();
        }
        node.children.iter().find_map(title)
    }
    visible_nodes(shell, "theme-option")
        .iter()
        .map(|card| {
            (
                title(card).unwrap(),
                centre(card),
                has_class(card, "theme-option-active"),
            )
        })
        .collect()
}

fn has_class(node: &WidgetNode, class: &str) -> bool {
    node.class_tokens().iter().any(|token| token == class)
}

fn centre(node: &WidgetNode) -> (f32, f32) {
    let layout = node.layout;
    (
        layout.x + layout.width / 2.0,
        layout.y + layout.height / 2.0,
    )
}

fn visible_nodes(shell: &mut Shell, class: &str) -> Vec<WidgetNode> {
    fn collect(node: &WidgetNode, class: &str, out: &mut Vec<WidgetNode>) {
        if has_class(node, class) && node.layout.width > 0.0 {
            out.push(node.clone());
        }
        for child in node.children.iter() {
            collect(child, class, out);
        }
    }
    let mut found = Vec::new();
    collect(
        settings(shell).component.last_widget_tree().unwrap(),
        class,
        &mut found,
    );
    found
}

fn open_appearance_page(shell: &mut Shell) {
    settle(shell);
    for tab in visible_nodes(shell, "settings-nav-item") {
        click(shell, centre(&tab));
        settle(shell);
        if !theme_cards(shell).is_empty() {
            return;
        }
    }
    panic!("no tab shows the theme cards");
}

fn click(shell: &mut Shell, (x, y): (f32, f32)) {
    use mesh_core_presentation::WindowEvent;
    let surface_id = || SETTINGS.into();
    shell
        .presentation_engine
        .testing_push_event(WindowEvent::PointerMove {
            surface_id: surface_id(),
            x,
            y,
        });
    for pressed in [true, false] {
        shell
            .presentation_engine
            .testing_push_event(WindowEvent::PointerButton {
                surface_id: surface_id(),
                x,
                y,
                button: 0x110,
                pressed,
            });
    }
    shell.dispatch_wayland().unwrap();
}

fn highlighted_titles(shell: &mut Shell) -> Vec<String> {
    theme_cards(shell)
        .into_iter()
        .filter(|card| card.2)
        .map(|card| card.0)
        .collect()
}

/// Clicks every theme card and checks the settled frame against one repainted
/// from nothing. `finish` completes the selection the click requested.
fn assert_every_card_click_repaints(shell: &mut Shell, mut finish: impl FnMut(&mut Shell, &str)) {
    open_appearance_page(shell);
    let titles: Vec<_> = theme_cards(shell).into_iter().map(|card| card.0).collect();
    assert!(titles.len() > 2, "{titles:?}");
    for title in titles {
        // The theme active at the start may only be listed while it is active.
        let Some(card) = theme_cards(shell)
            .into_iter()
            .find(|card| card.0 == title && !card.2)
        else {
            continue;
        };
        let previous = shell.theme.active_snapshot().id.clone();
        click(shell, card.1);
        finish(shell, &title);
        assert_ne!(
            shell.theme.active_snapshot().id,
            previous,
            "{title} was not applied"
        );

        let after = settle(shell);
        let active = highlighted_titles(shell);
        assert_eq!(
            active,
            [title.clone()],
            "expected the highlighted card to match {}, cards: {:?}, Settings health: {:?}",
            shell.theme.active_snapshot().id.clone(),
            theme_cards(shell),
            shell
                .diagnostics
                .snapshot()
                .into_iter()
                .find(|module| module.module_id == SETTINGS)
                .map(|module| module.health)
        );

        settings(shell).component.theme_changed().unwrap();
        settings(shell).parent.paint_buffer = None;
        assert!(
            settle(shell) == after,
            "{title} left pixels of an older theme"
        );
    }
    let health = shell
        .diagnostics
        .snapshot()
        .into_iter()
        .find(|module| module.module_id == SETTINGS)
        .map(|module| format!("{:?}", module.health));
    assert!(
        !health
            .as_ref()
            .is_some_and(|health| health.contains("budget")),
        "{health:?}"
    );
}

#[test]
fn every_theme_card_click_repaints_settings() {
    let dir = tempfile::tempdir().unwrap();
    let (mut shell, _isolated) = shipped_shell(dir.path());
    assert_every_card_click_repaints(&mut shell, |_, _| {});
}

#[test]
fn every_theme_card_click_repaints_settings_after_a_worker_prepares_the_theme() {
    let dir = tempfile::tempdir().unwrap();
    let (mut shell, _isolated) = shipped_shell(dir.path());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    assert_every_card_click_repaints(&mut shell, |shell, selected| {
        assert!(
            shell.pending_control_plane_commit.is_some(),
            "the click selects a theme"
        );
        // The frame between the click and the commit still has the old theme.
        shell.render_components().unwrap();
        assert_eq!(
            highlighted_titles(shell),
            [selected],
            "the pending choice stays selected until the worker replies"
        );
        let mut requests = VecDeque::new();
        while shell.pending_control_plane_commit.is_some() {
            let message = rx.blocking_recv().unwrap();
            shell.handle_shell_message(&mut requests, message).unwrap();
        }
        shell.drain_requests(&mut requests).unwrap();
    });
}

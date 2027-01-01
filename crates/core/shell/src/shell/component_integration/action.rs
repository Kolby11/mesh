use super::*;
use crate::shell::types::IpcActionResponse;

const ISLAND: &str = "@island/dynamic-island";

fn shell_with(components: Vec<FrontendSurfaceComponent>) -> crate::shell::Shell {
    let mut shell = crate::shell::Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    for component in components {
        shell.register_component(Box::new(component));
    }
    shell.render_components().unwrap();
    shell
}

fn island_shell() -> crate::shell::Shell {
    shell_with(vec![
        GlassCatalog::with_extra_modules(&["dynamic-island"]).mount("dynamic-island"),
    ])
}

fn run(shell: &mut crate::shell::Shell, surface: &str, action: &str) -> IpcActionResponse {
    let (response, mut answer) = tokio::sync::oneshot::channel();
    let mut pending = VecDeque::new();
    shell
        .handle_shell_message(
            &mut pending,
            crate::shell::ShellMessage::IpcAction {
                surface: surface.into(),
                action: action.into(),
                response,
            },
        )
        .unwrap();
    shell.drain_requests(&mut pending).unwrap();
    shell.render_components().unwrap();
    answer.try_recv().unwrap()
}

fn invoked(surface: &str, action: &str) -> IpcActionResponse {
    IpcActionResponse::Invoked {
        surface: surface.into(),
        action: action.into(),
    }
}

fn refusal(response: IpcActionResponse) -> String {
    match response {
        IpcActionResponse::Refused { reason } => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn focus_requests(shell: &crate::shell::Shell) -> usize {
    shell
        .presentation_engine
        .testing_keyboard_focus_requests()
        .len()
}

/// `mesh-shell action @island/dynamic-island search` from a compositor bind.
#[test]
fn an_action_opens_the_island_panel_and_moves_the_keyboard_to_it() {
    let mut shell = island_shell();
    assert_eq!(shell.keyboard_focus_surface, None);

    assert_eq!(run(&mut shell, ISLAND, "search"), invoked(ISLAND, "search"));
    assert_eq!(shell.keyboard_focus_surface.as_deref(), Some(ISLAND));
    assert_eq!(focus_requests(&shell), 1);

    assert_eq!(run(&mut shell, ISLAND, "search"), invoked(ISLAND, "search"));
    assert_eq!(
        focus_requests(&shell),
        1,
        "the press that closes the panel does not take the keyboard"
    );
    assert!(shell.user_activation.is_none());
}

#[test]
fn an_action_that_takes_the_keyboard_shows_its_hidden_surface() {
    let mut shell = island_shell();
    let mut emitted = shell
        .apply_request(CoreRequest::HideSurface {
            surface_id: ISLAND.into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell.core.surfaces.get_mut(ISLAND).unwrap().visible = false;

    assert_eq!(run(&mut shell, ISLAND, "clock"), invoked(ISLAND, "clock"));
    assert!(shell.core.surfaces[ISLAND].visible);
    assert_eq!(shell.keyboard_focus_surface.as_deref(), Some(ISLAND));
}

/// Only declared ids run. A function name is not an action, and a refusal
/// tells the caller what is.
#[test]
fn undeclared_actions_and_unknown_surfaces_are_refused() {
    let mut shell = island_shell();
    let reason = refusal(run(&mut shell, ISLAND, "togglePanel"));
    assert!(reason.contains("no action 'togglePanel'"), "{reason}");
    assert!(reason.contains("launcher"), "{reason}");
    let reason = refusal(run(&mut shell, "nowhere", "search"));
    assert!(reason.contains("no active surface"), "{reason}");
    assert_eq!(shell.keyboard_focus_surface, None);
}

#[test]
fn an_action_two_surfaces_declare_must_name_one() {
    let catalog = GlassCatalog::with_extra_modules(&["dynamic-island"]);
    let instances = ["@island/dynamic-island#a", "@island/dynamic-island#b"];
    let shell = shell_with(
        instances
            .iter()
            .map(|instance| catalog.mount_instance("dynamic-island", instance))
            .collect(),
    );
    assert_eq!(
        shell.action_among(&[0, 1], "bar", "search").unwrap_err(),
        format!(
            "action 'search' is ambiguous for 'bar'; name one of {}",
            instances.join(", ")
        )
    );
    assert_eq!(shell.action_among(&[1], instances[1], "search"), Ok(1));
}

#[test]
fn a_failing_handler_is_reported_and_leaves_the_keyboard_alone() {
    let mut component = test_frontend_component(
        "<template><box /></template><script lang=\"luau\">function open() error(\"boom\") end</script>",
    );
    declare_action(&mut component, "open", "open");
    declare_action(&mut component, "missing", "nowhere");
    let id = component.surface_id().to_owned();
    let mut shell = shell_with(vec![component]);
    for action in ["open", "missing"] {
        let reason = refusal(run(&mut shell, &id, action));
        assert!(reason.contains("failed"), "{reason}");
    }
    assert_eq!(shell.keyboard_focus_surface, None);
}

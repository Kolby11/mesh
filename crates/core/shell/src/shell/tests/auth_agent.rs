use super::session_lock::{
    RecordingComponent, key, lock, recording, request as apply, test_shell, text,
};
use super::*;
use crate::shell::auth_agent::AgentReply;
use crate::shell::auth_agent::tests::{FakeHelper, Script, agent_with, request};
use mesh_core_capability::CapabilityPolicy;
use mesh_core_frontend_shell_adapter::{AUTH_AGENT_INTERFACE, AUTH_AGENT_RESPOND_CAPABILITY};
use mesh_core_presentation::{WindowEvent, WindowKeyEvent};
use mesh_core_wayland::SurfaceRole;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot::{self, error::TryRecvError};

const PROMPT: &str = "@mesh/auth-prompt";
const LAUNCHER: &str = "@mesh/launcher";

struct Fixture {
    shell: Shell,
    keys: Arc<Mutex<Vec<String>>>,
    launcher_keys: Arc<Mutex<Vec<String>>>,
    lengths: Arc<Mutex<Vec<usize>>>,
}

fn grant(shell: &mut Shell, module_id: &str) {
    let capabilities = vec![AUTH_AGENT_RESPOND_CAPABILITY.to_owned()];
    let granted = CapabilityPolicy::from_approvals([(module_id.to_owned(), capabilities.clone())])
        .resolve(module_id, &capabilities, &[])
        .unwrap();
    shell.effective_capabilities = Arc::new(HashMap::from([(module_id.to_owned(), granted)]));
}

fn fixture(helper: &Arc<FakeHelper>) -> Fixture {
    let mut shell = test_shell("lock-pw");
    shell.auth_agent = agent_with(Arc::clone(helper));
    let (launcher, launcher_keys) = recording(LAUNCHER, SurfaceRole::Layer);
    shell.register_component(launcher);
    let (prompt, keys) = recording(PROMPT, SurfaceRole::Layer);
    let prompt = Box::new(RecordingComponent {
        auth_prompt: true,
        ..*prompt
    });
    let lengths = prompt.lengths.clone();
    shell.register_component(prompt);
    grant(&mut shell, PROMPT);
    shell.claim_keyboard_focus_for_surface(LAUNCHER);
    Fixture {
        shell,
        keys,
        launcher_keys,
        lengths,
    }
}

fn users() -> [(u32, &'static str); 1] {
    [(4_000_000_001, "ada")]
}

/// Bring a request on screen and wait for the helper's prompt.
fn ask(shell: &mut Shell, cookie: &str) -> oneshot::Receiver<AgentReply> {
    let (request, outcome) = request(cookie, &users());
    shell.auth_agent.begin(request, Instant::now());
    settle(shell, |shell| phase(shell) == "prompt");
    outcome
}

fn phase(shell: &Shell) -> String {
    shell.auth_agent.state_payload(Instant::now())["phase"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn settle(shell: &mut Shell, done: impl Fn(&Shell) -> bool) {
    for _ in 0..1000 {
        let mut requests = shell.sync_auth_agent().unwrap();
        shell.show_secret_lengths();
        shell.drain_requests(&mut requests).unwrap();
        if done(shell) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("the agent did not settle");
}

fn send(shell: &mut Shell, events: impl IntoIterator<Item = WindowEvent>) {
    for event in events {
        shell.presentation_engine.testing_push_event(event);
    }
    shell.dispatch_wayland().unwrap();
}

fn command(shell: &mut Shell, name: &str, source: &str) -> String {
    let payload = serde_json::json!({ "text": "x", "uid": 1 });
    shell.apply_auth_agent_command(name, &payload, source)["status"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn a_request_shows_the_dialog_and_the_typed_password_stays_in_the_core() {
    let helper = FakeHelper::new("hunter2", Script::Password);
    let Fixture {
        mut shell,
        keys,
        launcher_keys,
        lengths,
    } = fixture(&helper);
    assert!(
        !shell.surface_is_effectively_visible(PROMPT),
        "the dialog is hidden whatever its manifest says"
    );
    let mut outcome = ask(&mut shell, "c1");
    assert!(shell.surface_is_effectively_visible(PROMPT));
    assert_eq!(shell.keyboard_focus_surface.as_deref(), Some(PROMPT));

    // What was being typed when it appeared goes nowhere.
    send(
        &mut shell,
        [
            text(LAUNCHER, "x"),
            key(PROMPT, "Enter"),
            key(PROMPT, "Escape"),
        ],
    );
    assert!(shell.auth_agent.typed().is_empty());
    assert_eq!(outcome.try_recv(), Err(TryRecvError::Empty));

    shell.auth_agent.open_to_input();
    send(
        &mut shell,
        [
            WindowEvent::KeyboardEnter {
                surface_id: Arc::from(LAUNCHER),
            },
            text(LAUNCHER, "y"),
            key(PROMPT, "h"),
            text(PROMPT, "hunter"),
            text(PROMPT, "2"),
            key(PROMPT, "Tab"),
        ],
    );
    assert_eq!(shell.keyboard_focus_surface.as_deref(), Some(PROMPT));
    assert_eq!(shell.auth_agent.typed().as_bytes(), b"hunter2");
    assert_eq!(*keys.lock().unwrap(), ["Tab"]);
    assert!(launcher_keys.lock().unwrap().is_empty());
    assert_eq!(*lengths.lock().unwrap(), [6, 7]);

    send(&mut shell, [key(PROMPT, "Enter")]);
    settle(&mut shell, |shell| !shell.auth_agent.is_open());
    assert_eq!(outcome.try_recv(), Ok(AgentReply::Completed));
    assert_eq!(lengths.lock().unwrap().last(), Some(&0));
    assert!(!shell.surface_is_effectively_visible(PROMPT));

    let snapshot = shell.latest_service_state.get(AUTH_AGENT_INTERFACE);
    assert!(!format!("{snapshot:?}").contains("hunter2"));
    assert!(!format!("{:?}", shell.debug.recent_method_calls).contains("hunter2"));
    assert!(!format!("{:?}", shell.diagnostics.snapshot()).contains("hunter2"));
}

#[test]
fn escape_and_the_cancel_method_dismiss_the_request() {
    let helper = FakeHelper::new("pw", Script::Password);
    let Fixture { mut shell, .. } = fixture(&helper);
    let mut outcome = ask(&mut shell, "c1");
    shell.auth_agent.open_to_input();
    send(&mut shell, [key(PROMPT, "Escape")]);
    assert_eq!(outcome.try_recv(), Ok(AgentReply::Cancelled));

    let mut outcome = ask(&mut shell, "c2");
    assert_eq!(command(&mut shell, "cancel", LAUNCHER), "not_the_dialog");
    assert_eq!(outcome.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(command(&mut shell, "cancel", PROMPT), "applied");
    assert_eq!(outcome.try_recv(), Ok(AgentReply::Cancelled));
}

#[test]
fn no_script_module_or_client_can_answer_or_show_the_dialog() {
    let helper = FakeHelper::new("pw", Script::Password);
    let Fixture { mut shell, .. } = fixture(&helper);
    for show in [
        CoreRequest::ShowSurface {
            surface_id: PROMPT.into(),
        },
        CoreRequest::ToggleSurface {
            surface_id: PROMPT.into(),
        },
        CoreRequest::ActivatePopover {
            surface_id: PROMPT.into(),
            trigger_surface: LAUNCHER.into(),
            trigger_key: String::new(),
            focus: true,
        },
    ] {
        apply(&mut shell, show);
        assert!(!shell.surface_is_effectively_visible(PROMPT));
    }

    let mut outcome = ask(&mut shell, "c1");
    apply(
        &mut shell,
        CoreRequest::HideSurface {
            surface_id: PROMPT.into(),
        },
    );
    assert!(shell.surface_is_effectively_visible(PROMPT));
    assert_eq!(command(&mut shell, "submit", PROMPT), "not_ready");
    shell.auth_agent.open_to_input();
    shell.auth_agent.typed_mut().unwrap().push_str("pw", 64);
    for method in ["submit", "respond", "choose_identity"] {
        assert_eq!(command(&mut shell, method, LAUNCHER), "not_the_dialog");
        assert_eq!(command(&mut shell, method, PROMPT), "no_user_input");
    }
    let refusal = shell.apply_ipc_action(PROMPT, "submit").unwrap().0;
    assert!(matches!(
        refusal,
        crate::shell::types::IpcActionResponse::Refused { .. }
    ));
    // A key held since before the dialog appeared.
    send(
        &mut shell,
        [WindowEvent::Key {
            surface_id: Arc::from(PROMPT),
            event: WindowKeyEvent::Repeated("Enter".into(), Default::default()),
        }],
    );
    assert_eq!(phase(&shell), "prompt");
    assert_eq!(outcome.try_recv(), Err(TryRecvError::Empty));
}

#[test]
fn locking_the_session_dismisses_every_request() {
    let helper = FakeHelper::new("pw", Script::Password);
    let Fixture { mut shell, .. } = fixture(&helper);
    let mut first = ask(&mut shell, "c1");
    let (second, mut second_outcome) = request("c2", &users());
    shell.auth_agent.begin(second, Instant::now());
    shell.auth_agent.typed_mut().unwrap().push_str("half", 64);
    lock(&mut shell);
    settle(&mut shell, |shell| !shell.auth_agent.is_open());
    assert_eq!(first.try_recv(), Ok(AgentReply::Cancelled));
    assert_eq!(second_outcome.try_recv(), Ok(AgentReply::Cancelled));
    assert!(!shell.surface_is_effectively_visible(PROMPT));
    assert!(shell.auth_agent.typed().is_empty());

    let (while_locked, mut outcome) = request("c3", &users());
    shell.auth_agent.begin(while_locked, Instant::now());
    settle(&mut shell, |shell| !shell.auth_agent.is_open());
    assert_eq!(outcome.try_recv(), Ok(AgentReply::Cancelled));
}

#[test]
fn a_broken_or_ungranted_dialog_refuses_instead_of_hanging() {
    let helper = FakeHelper::new("pw", Script::Password);
    let Fixture { mut shell, .. } = fixture(&helper);
    let mut outcome = ask(&mut shell, "c1");
    let index = shell.auth_prompt_index().unwrap();
    shell.components[index].quarantined = true;
    settle(&mut shell, |shell| !shell.auth_agent.is_open());
    assert!(matches!(outcome.try_recv(), Ok(AgentReply::Failed(_))));
    assert!(!shell.surface_is_effectively_visible(PROMPT));

    shell.components[index].quarantined = false;
    assert!(shell.auth_prompt_index().is_some());
    shell.effective_capabilities = Arc::new(HashMap::new());
    assert!(shell.auth_prompt_index().is_none());
}

#[test]
fn the_pointer_reaches_the_dialog_and_key_names_do_not() {
    let helper = FakeHelper::new("pw", Script::Password);
    let Fixture {
        mut shell, keys, ..
    } = fixture(&helper);
    let _outcome = ask(&mut shell, "c1");
    shell.auth_agent.open_to_input();
    send(
        &mut shell,
        [
            key(PROMPT, "p"),
            WindowEvent::Key {
                surface_id: Arc::from(PROMPT),
                event: WindowKeyEvent::Released("p".into()),
            },
            WindowEvent::PointerButton {
                surface_id: Arc::from(PROMPT),
                x: 1.0,
                y: 1.0,
                button: mesh_core_presentation::PRIMARY_POINTER_BUTTON,
                pressed: true,
            },
        ],
    );
    assert_eq!(*keys.lock().unwrap(), ["press"]);
}

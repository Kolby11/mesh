use super::*;
use crate::shell::session_lock::{LockPhase, LockUser, SessionLockAuthority, TestAuthenticator};
use mesh_core_frontend_shell_adapter::SessionSecret;
use mesh_core_presentation::{
    PresentationEngine, SessionLockEvent, SessionLockStatus, WindowEvent,
};
use std::sync::{Arc, Mutex};

const LOCK_UI: &str = "@mesh/lock-screen";
const FALLBACK: &str = "mesh-lock-fallback:1";

/// A component that records the keyboard input it is handed.
struct RecordingComponent {
    surface_id: String,
    role: mesh_core_wayland::SurfaceRole,
    keys: Arc<Mutex<Vec<String>>>,
}

impl types::ShellComponent for RecordingComponent {
    fn id(&self) -> &str {
        &self.surface_id
    }

    fn surface_id(&self) -> &str {
        &self.surface_id
    }

    fn mount(
        &mut self,
        _ctx: types::ComponentContext,
    ) -> Result<Vec<CoreRequest>, types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &types::CoreEvent,
    ) -> Result<Vec<CoreRequest>, types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        _event: &ServiceEvent,
    ) -> Result<Vec<CoreRequest>, types::ComponentError> {
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<CoreRequest>, types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        false
    }

    fn render(
        &mut self,
        _surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), types::ComponentError> {
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: types::SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), types::ComponentError> {
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), types::ComponentError> {
        Ok(())
    }

    fn surface_role(&self) -> mesh_core_wayland::SurfaceRole {
        self.role
    }

    fn handle_input(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _width: u32,
        _height: u32,
        input: ComponentInput,
    ) -> Result<Vec<CoreRequest>, types::ComponentError> {
        match input {
            ComponentInput::KeyPressed { key, .. } => self.keys.lock().unwrap().push(key),
            ComponentInput::TextInput { text } => self.keys.lock().unwrap().push(text),
            _ => {}
        }
        Ok(Vec::new())
    }
}

fn recording(
    surface_id: &str,
    role: mesh_core_wayland::SurfaceRole,
) -> (Box<RecordingComponent>, Arc<Mutex<Vec<String>>>) {
    let keys = Arc::new(Mutex::new(Vec::new()));
    (
        Box::new(RecordingComponent {
            surface_id: surface_id.into(),
            role,
            keys: keys.clone(),
        }),
        keys,
    )
}

fn test_shell(password: &'static str) -> Shell {
    let mut shell = Shell::new();
    shell.presentation_engine = PresentationEngine::testing_with_popup_support(true);
    shell.session_lock = SessionLockAuthority::new(
        Arc::new(TestAuthenticator::accepting(password)),
        LockUser {
            name: "tester".into(),
            ..LockUser::default()
        },
    );
    shell
}

fn request(shell: &mut Shell, request: CoreRequest) {
    let mut emitted = shell.apply_request(request).unwrap();
    shell.drain_requests(&mut emitted).unwrap();
}

fn lock(shell: &mut Shell) {
    request(shell, CoreRequest::LockSession);
    assert_eq!(
        shell.presentation_engine.session_lock_status(),
        SessionLockStatus::Pending
    );
    shell
        .presentation_engine
        .testing_answer_session_lock(SessionLockEvent::Locked);
    shell.sync_session_lock().unwrap();
    assert_eq!(shell.session_lock.phase(), LockPhase::Locked);
}

/// Let the authentication worker finish, as later loop turns would.
fn settle(shell: &mut Shell) {
    for _ in 0..500 {
        shell.sync_session_lock().unwrap();
        if shell.session_lock.phase() != LockPhase::Authenticating {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("authentication did not finish");
}

fn authenticate(shell: &mut Shell, password: &str) {
    request(
        shell,
        CoreRequest::AuthenticateSession {
            secret: SessionSecret::new(password),
        },
    );
    settle(shell);
}

fn key(surface_id: &str, name: &str) -> WindowEvent {
    WindowEvent::Key {
        surface_id: Arc::from(surface_id),
        event: mesh_core_presentation::WindowKeyEvent::Pressed(name.into(), Default::default()),
    }
}

fn text(surface_id: &str, text: &str) -> WindowEvent {
    WindowEvent::TextInput {
        surface_id: Arc::from(surface_id),
        text: Arc::from(text),
    }
}

#[test]
fn lock_wrong_password_then_correct_password_unlocks() {
    let mut shell = test_shell("correct horse");
    let (ui, _) = recording(LOCK_UI, mesh_core_wayland::SurfaceRole::Lock);
    shell.register_component(ui);
    assert!(
        !shell.surface_is_effectively_visible(LOCK_UI),
        "a lock surface starts hidden whatever its manifest says"
    );

    lock(&mut shell);
    assert!(shell.surface_is_effectively_visible(LOCK_UI));
    assert_eq!(shell.keyboard_focus_surface.as_deref(), Some(LOCK_UI));

    authenticate(&mut shell, "wrong");
    assert_eq!(shell.session_lock.phase(), LockPhase::Locked);
    assert_eq!(shell.presentation_engine.testing_unlock_count(), 0);
    assert!(shell.surface_is_effectively_visible(LOCK_UI));

    authenticate(&mut shell, "correct horse");
    assert_eq!(shell.session_lock.phase(), LockPhase::Unlocked);
    assert_eq!(shell.presentation_engine.testing_unlock_count(), 1);
    assert_eq!(
        shell.presentation_engine.session_lock_status(),
        SessionLockStatus::Unlocked
    );
    assert!(!shell.surface_is_effectively_visible(LOCK_UI));
}

#[test]
fn a_crashed_lock_ui_keeps_the_session_locked_and_the_core_fallback_unlocks() {
    let mut shell = test_shell("pw");
    let (ui, _) = recording(LOCK_UI, mesh_core_wayland::SurfaceRole::Lock);
    shell.register_component(ui);
    lock(&mut shell);

    let index = shell.lock_ui_index().unwrap();
    shell.components[index].quarantined = true;
    shell.sync_session_lock().unwrap();
    assert_eq!(shell.session_lock.phase(), LockPhase::Locked);
    assert!(shell.session_lock.ui_failed());
    assert_eq!(shell.presentation_engine.testing_unlock_count(), 0);
    assert!(
        !shell.surface_is_effectively_visible(LOCK_UI),
        "the crashed UI is unmapped so the fallback covers its output"
    );

    // Recovering the component later in the same lock does not bring it back.
    shell.components[index].quarantined = false;
    shell.sync_session_lock().unwrap();
    assert!(shell.session_lock.ui_failed());

    for event in [
        text(FALLBACK, "x"),
        key(FALLBACK, "Backspace"),
        text(FALLBACK, "p"),
    ] {
        shell.presentation_engine.testing_push_event(event);
    }
    shell.dispatch_wayland().unwrap();
    shell.sync_session_lock().unwrap();
    assert_eq!(shell.presentation_engine.testing_lock_indicator().typed, 1);

    for event in [text(FALLBACK, "w"), key(FALLBACK, "Enter")] {
        shell.presentation_engine.testing_push_event(event);
    }
    shell.dispatch_wayland().unwrap();
    settle(&mut shell);
    assert_eq!(shell.session_lock.phase(), LockPhase::Unlocked);
    assert_eq!(shell.presentation_engine.testing_unlock_count(), 1);
}

#[test]
fn without_a_lock_ui_the_fallback_takes_input_and_wrong_passwords_stay_locked() {
    let mut shell = test_shell("pw");
    lock(&mut shell);
    assert!(shell.session_lock.ui_failed());
    for event in [text(FALLBACK, "nope"), key(FALLBACK, "Enter")] {
        shell.presentation_engine.testing_push_event(event);
    }
    shell.dispatch_wayland().unwrap();
    settle(&mut shell);
    assert_eq!(shell.session_lock.phase(), LockPhase::Locked);
    assert_eq!(shell.presentation_engine.testing_unlock_count(), 0);
    assert_eq!(
        shell.presentation_engine.testing_lock_indicator().state,
        mesh_core_presentation::LockIndicatorState::Failed
    );
}

#[test]
fn keyboard_input_while_locked_reaches_only_the_lock_ui() {
    let mut shell = test_shell("pw");
    let (launcher, launcher_keys) =
        recording("@mesh/launcher", mesh_core_wayland::SurfaceRole::Layer);
    shell.register_component(launcher);
    let (ui, ui_keys) = recording(LOCK_UI, mesh_core_wayland::SurfaceRole::Lock);
    shell.register_component(ui);
    shell.keyboard_focus_surface = Some("@mesh/launcher".into());

    lock(&mut shell);
    for event in [
        text(FALLBACK, "s"),
        key("@mesh/launcher", "Enter"),
        text(LOCK_UI, "e"),
    ] {
        shell.presentation_engine.testing_push_event(event);
    }
    shell.dispatch_wayland().unwrap();

    assert!(
        launcher_keys.lock().unwrap().is_empty(),
        "a surface focused before the lock must not see typing"
    );
    assert_eq!(*ui_keys.lock().unwrap(), ["s", "e"]);
}

#[test]
fn lock_is_refused_when_it_could_not_be_unlocked() {
    let mut shell = test_shell("pw");
    shell.session_lock = SessionLockAuthority::new(
        Arc::new(TestAuthenticator::unavailable()),
        LockUser::default(),
    );
    request(&mut shell, CoreRequest::LockSession);
    assert_eq!(shell.session_lock.phase(), LockPhase::Unlocked);
    assert_eq!(
        shell.presentation_engine.session_lock_status(),
        SessionLockStatus::Unlocked
    );

    let mut shell = test_shell("pw");
    shell
        .presentation_engine
        .testing_set_session_lock_supported(false);
    request(&mut shell, CoreRequest::LockSession);
    assert_eq!(shell.session_lock.phase(), LockPhase::Unlocked);
}

#[test]
fn ipc_lock_answers_with_the_compositor_outcome() {
    use crate::shell::types::IpcLockResponse;
    use tokio::sync::oneshot::{self, error::TryRecvError};

    let mut shell = test_shell("pw");
    let (response, mut outcome) = oneshot::channel();
    shell.apply_ipc_lock(response).unwrap();
    assert!(matches!(outcome.try_recv(), Err(TryRecvError::Empty)));
    shell
        .presentation_engine
        .testing_answer_session_lock(SessionLockEvent::Locked);
    shell.sync_session_lock().unwrap();
    assert_eq!(outcome.try_recv(), Ok(IpcLockResponse::Locked));

    let (response, mut outcome) = oneshot::channel();
    shell.apply_ipc_lock(response).unwrap();
    assert_eq!(outcome.try_recv(), Ok(IpcLockResponse::Locked));

    let mut shell = test_shell("pw");
    let (response, mut outcome) = oneshot::channel();
    shell.apply_ipc_lock(response).unwrap();
    shell
        .presentation_engine
        .testing_answer_session_lock(SessionLockEvent::Finished);
    shell.sync_session_lock().unwrap();
    assert!(matches!(
        outcome.try_recv(),
        Ok(IpcLockResponse::Refused { reason }) if reason.contains("compositor ended")
    ));

    let mut shell = test_shell("pw");
    shell.session_lock = SessionLockAuthority::new(
        Arc::new(TestAuthenticator::unavailable()),
        LockUser::default(),
    );
    let (response, mut outcome) = oneshot::channel();
    shell.apply_ipc_lock(response).unwrap();
    assert!(matches!(
        outcome.try_recv(),
        Ok(IpcLockResponse::Refused { .. })
    ));
}

#[test]
fn requests_cannot_show_hide_or_retarget_the_lock_surface() {
    let mut shell = test_shell("pw");
    let (ui, _) = recording(LOCK_UI, mesh_core_wayland::SurfaceRole::Lock);
    shell.register_component(ui);

    request(
        &mut shell,
        CoreRequest::ShowSurface {
            surface_id: LOCK_UI.into(),
        },
    );
    assert!(!shell.surface_is_effectively_visible(LOCK_UI));

    lock(&mut shell);
    request(
        &mut shell,
        CoreRequest::HideSurface {
            surface_id: LOCK_UI.into(),
        },
    );
    assert!(shell.surface_is_effectively_visible(LOCK_UI));
    request(
        &mut shell,
        CoreRequest::SetSurfaceRole {
            surface_id: LOCK_UI.into(),
            role: mesh_core_wayland::SurfaceRole::Window,
        },
    );
    assert_eq!(
        shell.components[shell.lock_ui_index().unwrap()]
            .component
            .surface_role(),
        mesh_core_wayland::SurfaceRole::Lock
    );
    assert_eq!(shell.session_lock.phase(), LockPhase::Locked);
}

#[test]
fn the_ipc_lock_command_has_no_unlock_counterpart() {
    assert!(matches!(
        parse_ipc_command("shell:lock"),
        Some(CoreRequest::LockSession)
    ));
    assert!(parse_ipc_command("shell:unlock").is_none());
}

use super::*;
use crate::shell::session_lock::{LockPhase, LockUser, SessionLockAuthority, TestAuthenticator};
use mesh_core_frontend_shell_adapter::TextInputState;
use mesh_core_presentation::{
    PresentationEngine, SessionLockEvent, SessionLockStatus, WindowEvent,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const LOCK_UI: &str = "@mesh/lock-screen";
const FALLBACK: &str = "mesh-lock-fallback:1";

/// A component that records the keyboard input it is handed.
pub(super) struct RecordingComponent {
    pub(super) surface_id: String,
    pub(super) role: mesh_core_wayland::SurfaceRole,
    pub(super) auth_prompt: bool,
    pub(super) keys: Arc<Mutex<Vec<String>>>,
    /// Whether the focused element is a password field.
    pub(super) masked: Arc<AtomicBool>,
    /// Lengths written into its password field.
    pub(super) lengths: Arc<Mutex<Vec<usize>>>,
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

    fn is_auth_prompt(&self) -> bool {
        self.auth_prompt
    }

    fn text_input_state(&self) -> Option<TextInputState> {
        self.masked.load(Ordering::SeqCst).then(|| TextInputState {
            surrounding_text: String::new(),
            cursor: 0,
            anchor: 0,
            masked: true,
        })
    }

    fn set_secret_length(
        &mut self,
        characters: usize,
    ) -> Result<Option<Vec<CoreRequest>>, types::ComponentError> {
        self.lengths.lock().unwrap().push(characters);
        Ok(Some(Vec::new()))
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
            ComponentInput::KeyReleased { key, .. } => {
                self.keys.lock().unwrap().push(format!("-{key}"));
            }
            ComponentInput::PointerButton { pressed: true, .. } => {
                self.keys.lock().unwrap().push("press".into());
            }
            ComponentInput::TextInput { text } => self.keys.lock().unwrap().push(text),
            _ => {}
        }
        Ok(Vec::new())
    }
}

pub(super) fn recording(
    surface_id: &str,
    role: mesh_core_wayland::SurfaceRole,
) -> (Box<RecordingComponent>, Arc<Mutex<Vec<String>>>) {
    let keys = Arc::new(Mutex::new(Vec::new()));
    (
        Box::new(RecordingComponent {
            surface_id: surface_id.into(),
            role,
            auth_prompt: false,
            keys: keys.clone(),
            masked: Arc::new(AtomicBool::new(true)),
            lengths: Arc::default(),
        }),
        keys,
    )
}

pub(super) fn test_shell(password: &'static str) -> Shell {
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

pub(super) fn request(shell: &mut Shell, request: CoreRequest) {
    let mut emitted = shell.apply_request(request).unwrap();
    shell.drain_requests(&mut emitted).unwrap();
}

pub(super) fn lock(shell: &mut Shell) {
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

/// Type into the lock UI and press its submit button.
fn authenticate(shell: &mut Shell, password: &str) {
    let index = shell.lock_ui_indices()[0];
    let surface_id = shell.components[index].surface_id.clone();
    shell
        .presentation_engine
        .testing_push_event(text(&surface_id, password));
    shell.dispatch_wayland().unwrap();
    request(shell, CoreRequest::AuthenticateSession);
    settle(shell);
}

pub(super) fn key(surface_id: &str, name: &str) -> WindowEvent {
    WindowEvent::Key {
        surface_id: Arc::from(surface_id),
        event: mesh_core_presentation::WindowKeyEvent::Pressed(name.into(), Default::default()),
    }
}

pub(super) fn text(surface_id: &str, text: &str) -> WindowEvent {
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

    shell
        .presentation_engine
        .testing_set_keyboard_layout(Some("Slovak"));
    lock(&mut shell);
    let state = shell.session_lock.state_payload(true, Instant::now());
    assert_eq!(state["keyboard_layout"], "Slovak");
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

    let index = shell.lock_ui_indices()[0];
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
    assert!(ui_keys.lock().unwrap().is_empty(), "nor does the lock UI");
    assert_eq!(shell.session_lock.typed().as_bytes(), b"se");
}

#[test]
fn the_lock_ui_learns_the_length_of_the_password_and_never_the_text() {
    let mut shell = test_shell("p w");
    let (ui, keys) = recording(LOCK_UI, mesh_core_wayland::SurfaceRole::Lock);
    let (masked, lengths) = (ui.masked.clone(), ui.lengths.clone());
    shell.register_component(ui);
    lock(&mut shell);
    let release = |name: &str| WindowEvent::Key {
        surface_id: Arc::from(LOCK_UI),
        event: mesh_core_presentation::WindowKeyEvent::Released(name.into()),
    };
    for event in [
        key(LOCK_UI, "p"),
        text(LOCK_UI, "p"),
        release("p"),
        key(LOCK_UI, "Space"),
        text(LOCK_UI, " "),
        release("Space"),
        key(LOCK_UI, "eacute"),
        text(LOCK_UI, "é"),
        key(LOCK_UI, "Backspace"),
        text(LOCK_UI, "w"),
        key(LOCK_UI, "ArrowLeft"),
        key(LOCK_UI, "Tab"),
    ] {
        shell.presentation_engine.testing_push_event(event);
    }
    shell.dispatch_wayland().unwrap();
    assert_eq!(*keys.lock().unwrap(), ["Tab"]);
    assert_eq!(*lengths.lock().unwrap(), [1, 2, 3, 2, 3]);

    // A focused button still takes Space and Enter.
    masked.store(false, Ordering::SeqCst);
    keys.lock().unwrap().clear();
    for event in [key(LOCK_UI, "Space"), text(LOCK_UI, " "), key(LOCK_UI, "Enter")] {
        shell.presentation_engine.testing_push_event(event);
    }
    shell.dispatch_wayland().unwrap();
    assert_eq!(*keys.lock().unwrap(), ["Space", "Enter"]);

    masked.store(true, Ordering::SeqCst);
    shell
        .presentation_engine
        .testing_push_event(key(LOCK_UI, "Enter"));
    shell.dispatch_wayland().unwrap();
    assert_eq!(lengths.lock().unwrap().last(), Some(&0), "the field empties");
    settle(&mut shell);
    assert_eq!(shell.session_lock.phase(), LockPhase::Unlocked);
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
fn module_actions_are_refused_while_the_session_is_locked() {
    use crate::shell::types::IpcActionResponse;
    let refusal = |shell: &mut Shell| match shell.apply_ipc_action("@mesh/bar", "open") {
        Ok((IpcActionResponse::Refused { reason }, requests)) => {
            assert!(requests.is_empty());
            reason
        }
        other => panic!("expected a refusal, got {:?}", other.map(|(outcome, _)| outcome)),
    };
    let mut shell = test_shell("pw");
    let (bar, _) = recording("@mesh/bar", mesh_core_wayland::SurfaceRole::Layer);
    shell.register_component(bar);
    assert!(refusal(&mut shell).contains("declares no actions"));
    lock(&mut shell);
    assert_eq!(refusal(&mut shell), "the session is locked");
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
        shell.components[shell.lock_ui_indices()[0]]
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

#[test]
fn multi_output_lock_ui_routes_per_monitor_focus_and_falls_back_atomically() {
    let mut shell = test_shell("pw");
    let (primary_ui, primary_keys) = recording(LOCK_UI, mesh_core_wayland::SurfaceRole::Lock);
    shell.register_component(primary_ui);
    let secondary_id = format!("{LOCK_UI}@DP-2");
    let (secondary_ui, secondary_keys) =
        recording(&secondary_id, mesh_core_wayland::SurfaceRole::Lock);
    shell.register_component(secondary_ui);
    shell
        .components
        .iter_mut()
        .find(|runtime| runtime.surface_id == secondary_id)
        .unwrap()
        .output_root = Some(LOCK_UI.into());

    lock(&mut shell);
    assert!(shell.surface_is_effectively_visible(LOCK_UI));
    assert!(shell.surface_is_effectively_visible(&secondary_id));
    assert_eq!(shell.keyboard_focus_surface.as_deref(), Some(LOCK_UI));

    // Typing on the secondary monitor's lock UI shifts focus there and
    // redirects subsequent fallback typing to the focused monitor's UI.
    for event in [text(&secondary_id, "a"), text(FALLBACK, "b")] {
        shell.presentation_engine.testing_push_event(event);
    }
    shell.dispatch_wayland().unwrap();
    assert_eq!(
        shell.keyboard_focus_surface.as_deref(),
        Some(secondary_id.as_str())
    );
    assert!(primary_keys.lock().unwrap().is_empty());
    assert!(secondary_keys.lock().unwrap().is_empty());
    assert_eq!(shell.session_lock.typed().as_bytes(), b"ab");

    // If any lock UI instance becomes unhealthy, every lock UI unmaps
    // atomically so the core fallback takes over every output.
    let secondary_index = shell
        .components
        .iter()
        .position(|runtime| runtime.surface_id == secondary_id)
        .unwrap();
    shell.components[secondary_index].quarantined = true;
    shell.sync_session_lock().unwrap();
    assert!(shell.session_lock.ui_failed());
    assert!(!shell.surface_is_effectively_visible(LOCK_UI));
    assert!(!shell.surface_is_effectively_visible(&secondary_id));
    assert!(shell.lock_fallback_takes_input());
}

#[test]
fn multi_output_lock_ui_mounts_per_output_on_lock_and_maps_hotplug_while_locked() {
    use super::common::isolated_settings_file;
    use mesh_core_surface_policy::outputs::OutputGeometry;
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let modules = dir.path().join("modules");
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
    let lock_dir = modules.join("lock");
    fs::create_dir_all(&lock_dir).unwrap();
    fs::write(
        lock_dir.join("module.json"),
        serde_json::json!({
            "name": "@test/lock", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "ui", "entry": "main.mesh",
                "surface": {"role": "lock"}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        lock_dir.join("main.mesh"),
        "<template><box><text>Lock</text></box></template>",
    )
    .unwrap();
    let desk = modules.join("desk");
    fs::create_dir_all(&desk).unwrap();
    fs::write(
        desk.join("module.json"),
        serde_json::json!({
            "name": "@test/desk", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "composition", "compose": {
                "resources": {"theme": "@test/theme"},
                "roots": {"@test/lock#default": {"module": "@test/lock"}}
            }}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        dir.path().join("module.json"),
        serde_json::json!({"mesh": {
            "schemaVersion": 1, "modulesDir": "modules", "modules": {
                "@test/theme": {"kind": "theme", "path": "theme"},
                "@test/lock": {"kind": "ui", "path": "lock"},
                "@test/desk": {"kind": "composition", "path": "desk"}
            }
        }})
        .to_string(),
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("profiles")).unwrap();
    fs::write(
        dir.path().join("profiles/desk.json"),
        serde_json::json!({
            "schemaVersion": 3, "revision": 1,
            "from": {"module": "@test/desk"},
            "roots": {},
            "settings": {"shell": {"outputs": {"mode": "primary", "primary": "DP-1"}}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(dir.path().join("active-profile"), "desk\n").unwrap();

    let mut shell = test_shell("pw");
    shell.presentation_engine.testing_set_outputs(vec![
        OutputGeometry::new("DP-1", 0, 0, 1920, 1080),
        OutputGeometry::new("DP-2", 1920, 0, 1920, 1080),
    ]);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    requests.extend(shell.reconcile_output_placement());
    shell.drain_requests(&mut requests).unwrap();

    // Unlocked: only the primary instance is mounted and hidden.
    assert_eq!(shell.lock_ui_indices().len(), 1);
    assert!(!shell.surface_is_effectively_visible("@test/lock#default"));

    // Locking mounts the secondary instance and maps both on the same turn.
    lock(&mut shell);
    let mut requests = shell.reconcile_output_placement();
    requests.extend(shell.sync_session_lock().unwrap());
    shell.drain_requests(&mut requests).unwrap();
    assert_eq!(shell.lock_ui_indices().len(), 2);
    assert!(shell.surface_is_effectively_visible("@test/lock#default"));
    assert!(shell.surface_is_effectively_visible("@test/lock#default@DP-2"));

    // Hotplugging a third output while locked mounts and maps it immediately.
    shell.presentation_engine.testing_set_outputs(vec![
        OutputGeometry::new("DP-1", 0, 0, 1920, 1080),
        OutputGeometry::new("DP-2", 1920, 0, 1920, 1080),
        OutputGeometry::new("HDMI-A-1", 3840, 0, 1920, 1080),
    ]);
    let mut requests = shell.reconcile_output_placement();
    requests.extend(shell.sync_session_lock().unwrap());
    shell.drain_requests(&mut requests).unwrap();
    assert_eq!(shell.lock_ui_indices().len(), 3);
    assert!(shell.surface_is_effectively_visible("@test/lock#default@HDMI-A-1"));

    // Unlocking unmaps every instance and retires the per-output extras.
    authenticate(&mut shell, "pw");
    let mut requests = shell.reconcile_output_placement();
    shell.drain_requests(&mut requests).unwrap();
    assert_eq!(shell.lock_ui_indices().len(), 1);
    assert!(!shell.surface_is_effectively_visible("@test/lock#default"));
}

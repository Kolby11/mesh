use super::common::isolated_settings_file;
use super::*;
use crate::shell::automation::{
    GrantOutcome, Inbound, Outbox, Scopes, default_automation_socket_path,
};
use crate::shell::session_lock::LockPhase;
use mesh_core_elements::Prop;
use mesh_core_frontend_shell_adapter::{AUTOMATION_INTERFACE, TextInputState};
use mesh_core_presentation::PresentationEngine;
use mesh_core_wayland::SurfaceRole;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

const PANEL: &str = "@test/panel";
const DIALOG: &str = "@test/dialog";

type Actions = Arc<Mutex<Vec<(String, String, Value)>>>;

/// A surface with a button, a text field and a password field.
struct Panel {
    id: &'static str,
    role: SurfaceRole,
    tree: WidgetNode,
    actions: Actions,
    typing_password: bool,
    auth_prompt: bool,
}

fn node(tag: &str, id: u64, key: &str) -> WidgetNode {
    let mut node = WidgetNode::new(tag);
    node.id = id;
    node.set_mesh_key(key);
    node
}

impl Panel {
    fn new(id: &'static str, actions: &Actions) -> Self {
        let mut root = node("box", 1, "root");
        let mut button = node("button", 2, "root/0");
        button.accessibility.activatable = true;
        button.accessibility.focusable = true;
        button.accessibility.label = Some("Mute".into());
        button
            .event_handlers
            .insert("click".into(), "onClick".into());
        let mut field = node("input", 3, "root/1");
        field.attributes.insert(Prop::Value, "hello".into());
        let mut password = node("input", 4, "root/2");
        password.attributes.insert(Prop::Type, "password".into());
        password.attributes.insert(Prop::Value, "hunter2".into());
        root.children.push(button);
        root.children.push(field);
        root.children.push(password);
        mesh_core_elements::normalize_accessibility(&mut root);
        Self {
            id,
            role: SurfaceRole::Layer,
            tree: root,
            actions: actions.clone(),
            typing_password: false,
            auth_prompt: false,
        }
    }
}

impl types::ShellComponent for Panel {
    fn id(&self) -> &str {
        self.id
    }

    fn surface_id(&self) -> &str {
        self.id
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

    fn surface_role(&self) -> SurfaceRole {
        self.role
    }

    fn is_auth_prompt(&self) -> bool {
        self.auth_prompt
    }

    fn last_widget_tree(&self) -> Option<&WidgetNode> {
        Some(&self.tree)
    }

    fn text_input_state(&self) -> Option<TextInputState> {
        self.typing_password.then(|| TextInputState {
            surrounding_text: String::new(),
            cursor: 0,
            anchor: 0,
            masked: true,
        })
    }

    fn apply_element_action(
        &mut self,
        node_key: &str,
        action: &str,
        args: Value,
    ) -> Option<Result<Vec<CoreRequest>, types::ComponentError>> {
        self.actions
            .lock()
            .unwrap()
            .push((node_key.into(), action.into(), args));
        Some(Ok(Vec::new()))
    }
}

struct Client {
    connection: u64,
    notifications: mpsc::Receiver<(&'static str, Value)>,
}

impl Client {
    fn connect(shell: &mut Shell, connection: u64) -> Self {
        let (outbox, notifications) = Outbox::channel();
        shell.receive_automation(Inbound::Connected {
            connection,
            process: Some("/usr/bin/test".into()),
            outbox,
        });
        Self {
            connection,
            notifications,
        }
    }

    fn call(&self, shell: &mut Shell, method: &str, params: Value) -> Result<Value, String> {
        let (respond, mut answered) = oneshot::channel();
        shell.receive_automation(Inbound::Request {
            connection: self.connection,
            method: method.into(),
            params,
            respond,
        });
        for _ in 0..500 {
            turn(shell);
            match answered.try_recv() {
                Ok(result) => return result.map_err(|error| error.kind.to_string()),
                Err(oneshot::error::TryRecvError::Empty) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                Err(oneshot::error::TryRecvError::Closed) => panic!("{method} was dropped"),
            }
        }
        panic!("{method} was not answered");
    }

    fn hello(&self, shell: &mut Shell, scopes: &[&str], token: Option<&str>) -> Value {
        let mut params = json!({ "client": "agent", "protocol": "1.0", "scopes": scopes });
        if let Some(token) = token {
            params["token"] = token.into();
        }
        self.call(shell, "automation.hello", params).unwrap()
    }
}

/// One loop turn, as far as automation is concerned.
fn turn(shell: &mut Shell) {
    let mut requests = shell.process_automation();
    shell.drain_requests(&mut requests).unwrap();
    shell.finish_automation_turn();
}

fn effective(capabilities: &[&str]) -> mesh_core_capability::EffectiveCapabilities {
    effective_for(DIALOG, capabilities)
}

fn effective_for(
    module: &str,
    capabilities: &[&str],
) -> mesh_core_capability::EffectiveCapabilities {
    let requested: Vec<String> = capabilities.iter().map(|id| id.to_string()).collect();
    mesh_core_capability::CapabilityPolicy::from_approvals([(module.into(), requested.clone())])
        .resolve(module, &requested, &[])
        .unwrap()
}

const READ: &[&str] = &["automation.read"];
const ALL: &[&str] = &["automation.read", "automation.act"];

struct Fixture {
    shell: Shell,
    actions: Actions,
    dir: tempfile::TempDir,
    _settings: Box<dyn std::any::Any>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let settings = isolated_settings_file(dir.path());
    let mut shell = Shell::new();
    shell.presentation_engine = PresentationEngine::testing_with_popup_support(true);
    let actions = Actions::default();
    mount(&mut shell, Panel::new(PANEL, &actions));
    Fixture {
        shell,
        actions,
        dir,
        _settings: Box::new(settings),
    }
}

fn mount(shell: &mut Shell, panel: Panel) {
    let id = panel.id;
    shell.register_component(Box::new(panel));
    shell.components.last_mut().unwrap().mounted = true;
    let mut shown = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: id.into(),
        })
        .unwrap();
    shell.drain_requests(&mut shown).unwrap();
    assert!(shell.surface_is_effectively_visible(id), "{id}");
}

fn grant(shell: &mut Shell, scopes: Scopes) -> GrantOutcome {
    let (reply, mut answered) = oneshot::channel();
    shell.grant_automation_client("agent", scopes, reply);
    for _ in 0..500 {
        turn(shell);
        if let Ok(outcome) = answered.try_recv() {
            return outcome;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("the grant was not answered");
}

fn granted_client(fixture: &mut Fixture, scopes: Scopes, ask: &[&str]) -> Client {
    let GrantOutcome::Created { token, .. } = grant(&mut fixture.shell, scopes) else {
        panic!("expected a new grant");
    };
    let client = Client::connect(&mut fixture.shell, 1);
    let hello = client.hello(&mut fixture.shell, ask, Some(&token));
    assert_eq!(hello["status"], "granted", "{hello}");
    client
}

#[test]
fn nothing_but_hello_answers_without_a_grant() {
    let mut fixture = fixture();
    let shell = &mut fixture.shell;
    let client = Client::connect(shell, 1);
    assert_eq!(
        client.call(shell, "tree.snapshot", json!({})),
        Err("hello_required".into())
    );
    let hello = client.hello(shell, ALL, None);
    assert_eq!(hello["status"], "pending");
    assert_eq!(hello["granted"], json!([]));
    assert!(hello.get("token").is_none());
    for method in ["tree.snapshot", "settings.get", "element.click", "no.such"] {
        assert_eq!(
            client.call(shell, method, json!({})),
            Err("unauthorized".into()),
            "{method}"
        );
    }
    assert!(fixture.actions.lock().unwrap().is_empty());
}

#[test]
fn a_read_grant_reads_and_never_acts() {
    let mut fixture = fixture();
    let client = granted_client(&mut fixture, Scopes::READ, READ);
    let shell = &mut fixture.shell;
    let tree = client.call(shell, "tree.snapshot", json!({})).unwrap();
    let text = tree.to_string();
    assert!(text.contains("Mute") && text.contains("hello"), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
    assert_eq!(
        client.call(
            shell,
            "element.click",
            json!({ "node_ref": "@test/panel::root/0" })
        ),
        Err("unauthorized".into())
    );
    assert!(fixture.actions.lock().unwrap().is_empty());
}

#[test]
fn acting_clicks_sets_values_and_spares_password_fields() {
    let mut fixture = fixture();
    let client = granted_client(&mut fixture, Scopes::ALL, ALL);
    let shell = &mut fixture.shell;
    let mut act = |method: &str, params: Value| client.call(shell, method, params);
    assert!(
        act(
            "element.click",
            json!({ "node_ref": "@test/panel::root/0" })
        )
        .is_ok()
    );
    assert!(
        act(
            "element.set_value",
            json!({ "node_ref": "@test/panel::root/1", "value": "bye" })
        )
        .is_ok()
    );
    assert_eq!(
        act(
            "element.set_value",
            json!({ "node_ref": "@test/panel::root/2", "value": "x" })
        ),
        Err("masked_input".into())
    );
    assert_eq!(
        act(
            "element.click",
            json!({ "node_ref": "@test/panel::root/9" })
        ),
        Err("stale_node".into())
    );
    assert_eq!(
        act(
            "element.click",
            json!({ "node_ref": "@test/panel::root/1" })
        ),
        Err("refused".into())
    );
    assert_eq!(
        *fixture.actions.lock().unwrap(),
        [
            ("root/0".into(), "click".into(), json!([])),
            ("root/1".into(), "commit_value".into(), json!(["bye"])),
        ]
    );
}

/// `element.click` does what a press does on a shipped surface: it opens a
/// managed popover from its trigger and flips a native switch.
#[test]
fn a_click_opens_a_popover_and_flips_a_native_switch() {
    let _lock = super::common::settings_env_lock();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let state = json!({ "available": true, "dnd": false, "notifications": [] });
    let mut harness = crate::shell::harness::ComponentHarness::mount(
        &root.join("config/module.json"),
        &root.join("modules/frontend/dnd-widget"),
        "@mesh/dnd-widget",
        &crate::shell::harness::MountOptions {
            props: [("panel".to_string(), json!(true))].into_iter().collect(),
            services: [(
                "mesh.notifications".to_string(),
                state.as_object().unwrap().clone(),
            )]
            .into(),
            ..Default::default()
        },
    )
    .unwrap();
    let wait = std::time::Duration::from_millis(400);
    harness.advance(wait).unwrap();

    let (shell, ..) = harness.accessibility_parts();
    let GrantOutcome::Created { token, .. } = grant(shell, Scopes::ALL) else {
        panic!("expected a new grant");
    };
    let client = Client::connect(shell, 1);
    client.hello(shell, ALL, Some(&token));
    let node_ref = |shell: &mut Shell, query: &str| {
        let found = client
            .call(shell, "tree.find", json!({ "query": query }))
            .unwrap();
        fn first(value: &Value) -> Option<Value> {
            match value {
                Value::Object(map) => map
                    .get("node_ref")
                    .cloned()
                    .or_else(|| map.values().find_map(first)),
                Value::Array(items) => items.iter().find_map(first),
                _ => None,
            }
        }
        first(&found).unwrap_or_else(|| panic!("{query}: {found}"))
    };

    let trigger = node_ref(shell, "role=button");
    client
        .call(shell, "element.click", json!({ "node_ref": trigger }))
        .unwrap();
    harness.advance(wait).unwrap();
    assert_eq!(harness.popups().len(), 1);

    let (shell, ..) = harness.accessibility_parts();
    let switch = node_ref(shell, "role=switch");
    client
        .call(shell, "element.click", json!({ "node_ref": switch }))
        .unwrap();
    harness.advance(wait).unwrap();
    let calls = harness.calls();
    assert_eq!(calls.len(), 1, "{calls:#?}");
    assert_eq!(calls[0].interface, "mesh.notifications");
    assert_eq!(calls[0].method, "set_dnd");
}

#[test]
fn a_locked_session_answers_only_hello_and_says_it_is_locked() {
    let mut fixture = fixture();
    let client = granted_client(&mut fixture, Scopes::ALL, ALL);
    let shell = &mut fixture.shell;
    let mut requests = shell.apply_request(CoreRequest::LockSession).unwrap();
    shell.drain_requests(&mut requests).unwrap();
    assert_ne!(shell.session_lock.phase(), LockPhase::Unlocked);
    for method in ["tree.snapshot", "surfaces.list", "surface.show"] {
        assert_eq!(
            client.call(shell, method, json!({})),
            Err("session_locked".into()),
            "{method}"
        );
    }
    let stranger = Client::connect(shell, 2);
    assert_eq!(stranger.hello(shell, READ, None)["status"], "locked");
    assert!(matches!(
        grant(shell, Scopes::ALL),
        GrantOutcome::Refused { .. }
    ));
}

#[test]
fn a_protected_surface_is_invisible_and_stops_every_action() {
    let mut fixture = fixture();
    let client = granted_client(&mut fixture, Scopes::ALL, ALL);
    let shell = &mut fixture.shell;
    shell.effective_capabilities = Arc::new(
        [(
            DIALOG.to_string(),
            effective(&["service.automation.consent"]),
        )]
        .into(),
    );
    let actions = fixture.actions.clone();
    mount(shell, Panel::new(DIALOG, &actions));

    let tree = client.call(shell, "tree.snapshot", json!({})).unwrap();
    assert!(!tree.to_string().contains(DIALOG), "{tree}");
    let surfaces = client.call(shell, "surfaces.list", json!({})).unwrap();
    let dialog = surfaces["surfaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|surface| surface["module"] == DIALOG)
        .unwrap();
    assert_eq!(dialog["protected"], true);
    for (method, params) in [
        (
            "element.click",
            json!({ "node_ref": "@test/dialog::root/0" }),
        ),
        (
            "element.click",
            json!({ "node_ref": "@test/panel::root/0" }),
        ),
        ("surface.hide", json!({ "surface": DIALOG })),
        (
            "settings.set",
            json!({ "namespace": "shell", "key": "theme.mode", "value": "dark" }),
        ),
    ] {
        assert_eq!(
            client.call(shell, method, params),
            Err("prompt_open".into()),
            "{method}"
        );
    }
    assert!(actions.lock().unwrap().is_empty());
}

#[test]
fn the_authentication_dialog_is_protected_by_its_role() {
    let mut fixture = fixture();
    let client = granted_client(&mut fixture, Scopes::ALL, ALL);
    let shell = &mut fixture.shell;
    let mut dialog = Panel::new(DIALOG, &fixture.actions);
    dialog.auth_prompt = true;
    shell.register_component(Box::new(dialog));
    let index = shell.components.len() - 1;
    shell.components[index].mounted = true;
    assert!(shell.is_protected_surface(index));
    assert!(shell.answers_only_to_input(index));
    assert!(
        client
            .call(shell, "surface.show", json!({ "surface": DIALOG }))
            .is_err()
    );
    assert!(!shell.surface_is_effectively_visible(DIALOG));
    let tree = client.call(shell, "tree.snapshot", json!({})).unwrap();
    assert!(!tree.to_string().contains(DIALOG), "{tree}");
}

#[test]
fn nothing_is_done_while_the_user_types_a_password() {
    let mut fixture = fixture();
    let client = granted_client(&mut fixture, Scopes::ALL, ALL);
    let shell = &mut fixture.shell;
    let actions = fixture.actions.clone();
    let mut typing = Panel::new("@test/login", &actions);
    typing.typing_password = true;
    mount(shell, typing);
    shell.keyboard_focus_surface = Some("@test/login".into());
    assert_eq!(
        client.call(
            shell,
            "element.click",
            json!({ "node_ref": "@test/panel::root/0" })
        ),
        Err("prompt_open".into())
    );
    assert!(actions.lock().unwrap().is_empty());
}

#[test]
fn a_grant_needs_its_token_and_ends_with_its_revocation() {
    let mut fixture = fixture();
    let client = granted_client(&mut fixture, Scopes::ALL, READ);
    let shell = &mut fixture.shell;

    // Asking for less than was granted keeps the rest away.
    assert_eq!(
        client.call(
            shell,
            "element.click",
            json!({ "node_ref": "@test/panel::root/0" })
        ),
        Err("unauthorized".into())
    );
    let impostor = Client::connect(shell, 2);
    let hello = impostor.hello(shell, READ, Some("guess"));
    assert_eq!(hello["status"], "pending", "{hello}");
    assert_eq!(hello["granted"], json!([]));

    let stored = std::fs::read_to_string(fixture.dir.path().join("settings.json")).unwrap();
    assert!(stored.contains("token_sha256"), "{stored}");

    shell.revoke_automation_client("agent", None).unwrap();
    assert_eq!(
        client.call(shell, "tree.snapshot", json!({})),
        Err("unauthorized".into()),
        "a revocation applies before it is stored"
    );
    for _ in 0..500 {
        turn(shell);
        let stored = std::fs::read_to_string(fixture.dir.path().join("settings.json")).unwrap();
        if !stored.contains("token_sha256") {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("the revocation was not stored");
}

#[test]
fn a_waiting_client_gets_its_token_once_after_approval() {
    let mut fixture = fixture();
    let shell = &mut fixture.shell;
    let mut client = Client::connect(shell, 1);
    assert_eq!(client.hello(shell, ALL, None)["status"], "pending");
    assert!(matches!(
        grant(shell, Scopes::READ),
        GrantOutcome::Approved { .. }
    ));
    let (method, notice) = client.notifications.try_recv().unwrap();
    assert_eq!(method, "automation.grant");
    assert!(notice.get("token").is_none(), "{notice}");

    let hello = client.hello(shell, READ, None);
    assert_eq!(hello["status"], "granted", "{hello}");
    assert_eq!(hello["token"].as_str().unwrap().len(), 64);
    assert!(client.hello(shell, READ, None).get("token").is_none());
    assert!(client.call(shell, "tree.snapshot", json!({})).is_ok());
}

#[test]
fn approval_through_the_service_needs_a_shown_consent_prompt() {
    let mut fixture = fixture();
    let shell = &mut fixture.shell;
    let client = Client::connect(shell, 1);
    client.hello(shell, ALL, None);
    let approve = |shell: &mut Shell, source: &str| {
        shell.apply_automation_command("approve", &json!({ "id": "1", "scope": "all" }), source)
    };
    assert_eq!(approve(shell, PANEL)["ok"], false);

    shell.effective_capabilities = Arc::new(
        [(
            DIALOG.to_string(),
            effective(&["service.automation.consent"]),
        )]
        .into(),
    );
    let actions = fixture.actions.clone();
    mount(shell, Panel::new(DIALOG, &actions));
    shell.components.last_mut().unwrap().painted = true;
    turn(shell);
    assert_eq!(
        approve(shell, DIALOG)["ok"],
        false,
        "too soon to have been read"
    );
    std::thread::sleep(std::time::Duration::from_millis(750));
    assert_eq!(approve(shell, PANEL)["ok"], false, "not the prompt");
    let approved = approve(shell, DIALOG);
    assert_eq!(approved["ok"], true, "{approved}");
}

/// A module that holds the consent capability approves only while its own
/// surface is the prompt on screen (docs/spec/11-automation-ipc.md §2.2).
#[test]
fn a_hidden_consent_module_cannot_approve_behind_a_shown_prompt() {
    const HIDDEN: &str = "@test/hidden-dialog";
    let mut fixture = fixture();
    let shell = &mut fixture.shell;
    let client = Client::connect(shell, 1);
    client.hello(shell, ALL, None);
    let consent = ["service.automation.consent"];
    shell.effective_capabilities = Arc::new(
        [
            (DIALOG.to_string(), effective(&consent)),
            (HIDDEN.to_string(), effective_for(HIDDEN, &consent)),
        ]
        .into(),
    );
    let actions = fixture.actions.clone();
    mount(shell, Panel::new(DIALOG, &actions));
    shell.components.last_mut().unwrap().painted = true;
    shell.register_component(Box::new(Panel::new(HIDDEN, &actions)));
    let hidden = shell.components.last_mut().unwrap();
    hidden.mounted = true;
    hidden.painted = true;
    assert!(!shell.surface_is_effectively_visible(HIDDEN));
    turn(shell);
    std::thread::sleep(std::time::Duration::from_millis(750));
    let approve = |shell: &mut Shell, source: &str| {
        shell.apply_automation_command("approve", &json!({ "id": "1", "scope": "all" }), source)
    };
    let behind = approve(shell, HIDDEN);
    assert_eq!(behind["ok"], false, "{behind}");
    let approved = approve(shell, DIALOG);
    assert_eq!(approved["ok"], true, "{approved}");
}

/// A grant given while a revocation is still on its way to disk must not hand
/// the revoked connection its access back in the meantime.
#[test]
fn a_new_grant_does_not_return_access_to_a_revoked_connection() {
    let mut fixture = fixture();
    let client = granted_client(&mut fixture, Scopes::ALL, ALL);
    let shell = &mut fixture.shell;
    shell.revoke_automation_client("agent", None).unwrap();
    let (reply, mut answered) = oneshot::channel();
    shell.grant_automation_client("agent", Scopes::ALL, reply);
    assert_eq!(
        client.call(shell, "tree.snapshot", json!({})),
        Err("unauthorized".into()),
        "the revocation still applies while both changes wait to be stored"
    );
    let token = (0..500)
        .find_map(|_| {
            turn(shell);
            std::thread::sleep(std::time::Duration::from_millis(2));
            match answered.try_recv() {
                Ok(GrantOutcome::Created { token, .. }) => Some(token),
                Ok(other) => panic!("expected a new grant, got {other:?}"),
                Err(_) => None,
            }
        })
        .expect("the grant was stored");
    assert_eq!(
        client.call(shell, "tree.snapshot", json!({})),
        Err("unauthorized".into()),
        "the old token proves nothing about the new grant"
    );
    let fresh = Client::connect(shell, 2);
    assert_eq!(fresh.hello(shell, ALL, Some(&token))["status"], "granted");
    assert!(fresh.call(shell, "tree.snapshot", json!({})).is_ok());
}

/// The token is handed out once, so a hello that is refused must leave it for
/// the next one.
#[test]
fn a_refused_hello_does_not_use_up_the_token() {
    let mut fixture = fixture();
    let shell = &mut fixture.shell;
    let client = Client::connect(shell, 1);
    assert_eq!(client.hello(shell, ALL, None)["status"], "pending");
    assert!(matches!(
        grant(shell, Scopes::READ),
        GrantOutcome::Approved { .. }
    ));
    let _waiting: Vec<Client> = (2..=5)
        .map(|connection| {
            let other = Client::connect(shell, connection);
            let hello = json!({
                "client": format!("other{connection}"),
                "protocol": "1.0",
                "scopes": READ,
            });
            let answer = other.call(shell, "automation.hello", hello).unwrap();
            assert_eq!(answer["status"], "pending", "{answer}");
            other
        })
        .collect();
    let wider = json!({ "client": "agent", "protocol": "1.0", "scopes": ALL });
    assert_eq!(
        client.call(shell, "automation.hello", wider),
        Err("busy".into()),
        "the consent queue is full"
    );
    let hello = client.hello(shell, READ, None);
    assert_eq!(hello["status"], "granted", "{hello}");
    assert_eq!(hello["token"].as_str().map(str::len), Some(64), "{hello}");
}

#[test]
fn first_day_automation_only_commits_valid_calendar_choices() {
    let mut fixture = fixture();
    let client = granted_client(&mut fixture, Scopes::ALL, ALL);
    let shell = &mut fixture.shell;
    let choose = |day: &str| json!({ "namespace": "shell", "key": "i18n.first_day", "value": day });
    let written = client
        .call(shell, "settings.set", choose("saturday"))
        .unwrap();
    assert_eq!(written["value"], "saturday");
    assert_eq!(written["layer"], "global");
    assert!(
        client
            .call(shell, "settings.set", choose("anyday"))
            .is_err()
    );
    let current = client
        .call(
            shell,
            "settings.get",
            json!({ "namespace": "shell", "key": "i18n.first_day" }),
        )
        .unwrap();
    assert_eq!(current["value"], "saturday");
    mesh_core_locale::set_week_start(mesh_core_locale::WeekStart::default());
}

#[test]
fn settings_can_be_changed_but_grants_cannot_be_seen_or_forged() {
    let mut fixture = fixture();
    let client = granted_client(&mut fixture, Scopes::ALL, ALL);
    let shell = &mut fixture.shell;
    let mode = json!({ "namespace": "shell", "key": "i18n.hour_cycle", "value": "h12" });
    let set = client.call(shell, "settings.set", mode).unwrap();
    assert_eq!(set["value"], "h12", "{set}");
    assert_eq!(set["layer"], "global");
    let all = client
        .call(shell, "settings.get", json!({ "namespace": "shell" }))
        .unwrap();
    assert!(!all.to_string().contains("token_sha256"), "{all}");
    assert_eq!(all["value"].get("automation"), None);
    for params in [
        json!({ "namespace": "shell", "key": "automation.clients", "value": {} }),
        json!({ "namespace": "shell", "key": "automation", "value": {} }),
    ] {
        assert_eq!(
            client.call(shell, "settings.set", params),
            Err("refused".into())
        );
    }
    assert_eq!(
        client.call(
            shell,
            "settings.get",
            json!({ "namespace": "shell", "key": "automation.clients" })
        ),
        Err("refused".into())
    );
}

#[test]
fn an_act_cannot_reach_grants_or_the_password_agent_through_a_module() {
    let mut fixture = fixture();
    let client = granted_client(&mut fixture, Scopes::ALL, ALL);
    for key in ["automation.clients", "auth_agent.enabled", "auth_agent"] {
        let refused = client.call(
            &mut fixture.shell,
            "settings.set",
            json!({ "namespace": "shell", "key": key, "value": false }),
        );
        assert!(refused.is_err(), "{key}");
    }
    let shell = &mut fixture.shell;
    let calls = [
        (AUTOMATION_INTERFACE, "revoke"),
        (AUTOMATION_INTERFACE, "make_read_only"),
        (AUTOMATION_INTERFACE, "approve"),
        ("mesh.settings", "set_auth_agent_enabled"),
        ("mesh.packages", "install"),
        ("mesh.packages", "restart_shell"),
    ];
    shell.note_user_gesture();
    assert!(
        calls
            .iter()
            .all(|(interface, command)| !shell.automation_drives(interface, command))
    );
    client
        .call(
            shell,
            "element.click",
            json!({ "node_ref": "@test/panel::root/0" }),
        )
        .unwrap();
    assert!(
        calls
            .iter()
            .all(|(interface, command)| shell.automation_drives(interface, command))
    );
    assert!(!shell.automation_drives("mesh.settings", "set_prop"));
    shell.note_user_gesture();
    assert!(!shell.automation_drives(AUTOMATION_INTERFACE, "revoke"));
}

#[test]
fn a_subscriber_hears_of_hidden_surfaces() {
    let mut fixture = fixture();
    let mut client = granted_client(&mut fixture, Scopes::ALL, ALL);
    let shell = &mut fixture.shell;
    while client.notifications.try_recv().is_ok() {}
    client
        .call(
            shell,
            "subscribe",
            json!({ "channels": ["surface.hidden"] }),
        )
        .unwrap();
    client
        .call(shell, "surface.hide", json!({ "surface": PANEL }))
        .unwrap();
    turn(shell);
    let (method, event) = client.notifications.try_recv().unwrap();
    assert_eq!(method, "automation.event");
    assert_eq!(
        event,
        json!({ "channel": "surface.hidden", "data": { "surface": PANEL } })
    );
    assert_eq!(
        client.call(shell, "tree.snapshot", json!({ "surface": PANEL })),
        Err("not_visible".into())
    );
}

#[test]
fn every_act_is_recorded_under_the_client_name() {
    let mut fixture = fixture();
    let client = granted_client(&mut fixture, Scopes::ALL, ALL);
    let shell = &mut fixture.shell;
    let set = json!({ "node_ref": "@test/panel::root/1", "value": "private text" });
    client.call(shell, "element.set_value", set).unwrap();
    let recorded = shell
        .debug
        .recent_method_calls
        .iter()
        .find(|call| call.command == "element.set_value")
        .unwrap();
    assert_eq!(recorded.source_module_id, "automation:agent");
    assert!(!format!("{recorded:?}").contains("private text"));
}

#[test]
fn the_socket_lives_in_a_directory_of_its_own() {
    assert!(default_automation_socket_path().ends_with("mesh/automation.sock"));
}

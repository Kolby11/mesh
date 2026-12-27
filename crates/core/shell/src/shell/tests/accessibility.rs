use super::common::settings_env_lock;
use super::*;
use crate::shell::harness::{ComponentHarness, ElementQuery, MountOptions, PointerAction};
use accesskit::{Role, TreeUpdate};
use accesskit_consumer::Tree as ConsumerTree;
use mesh_core_elements::{
    FrameSnapshot, LayoutRect, NodeId, NodeState, Prop, StableNodeIdentity, WidgetNode,
};
use mesh_core_presentation::PresentationEngine;
use mesh_core_presentation::accessibility::{
    AccessibilityAction, AccessibilityEvent, AccessibilityPlatform, AccessibilityWindow,
    AccessibilityWindowId,
};
use mesh_core_render::ACCESSIBILITY_WINDOW_NODE;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// One node as assistive technology holds it.
#[derive(Debug, Clone, PartialEq)]
struct Heard {
    id: u64,
    role: Role,
    name: String,
    bounds: Option<accesskit::Rect>,
    value: Option<String>,
    number: Option<f64>,
    expanded: Option<bool>,
    focused: bool,
}

struct HeardWindow {
    /// What the platform holds; `None` until it was given a complete tree.
    tree: Option<ConsumerTree>,
    updates: Vec<TreeUpdate>,
    focused: bool,
}

#[derive(Default)]
struct AssistiveState {
    listening: bool,
    events: Vec<AccessibilityEvent>,
    windows: BTreeMap<AccessibilityWindowId, HeardWindow>,
    opened: usize,
    closed: usize,
}

/// Stands in for AT-SPI: it applies every update to the tree a real adapter
/// would hold, which panics on an update that does not fit it.
#[derive(Clone, Default)]
struct Assistive(Arc<Mutex<AssistiveState>>);

struct NoChanges;
impl accesskit_consumer::TreeChangeHandler for NoChanges {
    fn node_added(&mut self, _node: &accesskit_consumer::Node) {}
    fn node_updated(&mut self, _old: &accesskit_consumer::Node, _new: &accesskit_consumer::Node) {}
    fn focus_moved(
        &mut self,
        _old: Option<&accesskit_consumer::Node>,
        _new: Option<&accesskit_consumer::Node>,
    ) {
    }
    fn node_removed(&mut self, _node: &accesskit_consumer::Node) {}
}

impl Assistive {
    fn platform(&self) -> Box<dyn AccessibilityPlatform> {
        Box::new(self.clone())
    }

    fn start_listening(&self) {
        let mut heard = self.0.lock().unwrap();
        heard.listening = true;
        heard.events.push(AccessibilityEvent::Activated);
    }

    fn stop_listening(&self) {
        let mut heard = self.0.lock().unwrap();
        heard.listening = false;
        let windows: Vec<_> = heard.windows.keys().copied().collect();
        for window in windows {
            heard.events.push(AccessibilityEvent::TreeDropped(window));
        }
        for window in heard.windows.values_mut() {
            window.tree = None;
        }
        heard.events.push(AccessibilityEvent::Deactivated);
    }

    fn ask(&self, window: AccessibilityWindowId, node: u64, action: AccessibilityAction) {
        self.0
            .lock()
            .unwrap()
            .events
            .push(AccessibilityEvent::Action {
                window,
                node,
                action,
            });
    }

    fn opened(&self) -> usize {
        self.0.lock().unwrap().opened
    }

    fn closed(&self) -> usize {
        self.0.lock().unwrap().closed
    }

    fn windows(&self) -> Vec<AccessibilityWindowId> {
        self.0.lock().unwrap().windows.keys().copied().collect()
    }

    fn updates(&self, window: AccessibilityWindowId) -> Vec<TreeUpdate> {
        self.0.lock().unwrap().windows[&window].updates.clone()
    }

    fn window_focused(&self, window: AccessibilityWindowId) -> bool {
        self.0.lock().unwrap().windows[&window].focused
    }

    /// Every node of `window`'s tree, parents first.
    fn heard(&self, window: AccessibilityWindowId) -> Vec<Heard> {
        fn walk(node: accesskit_consumer::Node<'_>, focus: Option<u64>, out: &mut Vec<Heard>) {
            out.push(Heard {
                id: node.locate().0.0,
                role: node.role(),
                name: node.label().unwrap_or_default(),
                bounds: node.raw_bounds(),
                value: node.value(),
                number: node.numeric_value(),
                expanded: node.data().is_expanded(),
                focused: focus == Some(node.locate().0.0),
            });
            for child in node.children() {
                walk(child, focus, out);
            }
        }
        let heard = self.0.lock().unwrap();
        let mut out = Vec::new();
        if let Some(tree) = heard.windows.get(&window).and_then(|window| window.tree.as_ref()) {
            let focus = tree.state().focus().map(|node| node.locate().0.0);
            walk(tree.state().root(), focus, &mut out);
        }
        out
    }

    fn find(&self, window: AccessibilityWindowId, role: Role, name: &str) -> Heard {
        // The deepest match: a surface root can share its control's role and name.
        self.heard(window)
            .into_iter()
            .rfind(|node| node.role == role && node.name.contains(name))
            .unwrap_or_else(|| {
                panic!(
                    "no {role:?} named {name:?} in {:#?}",
                    self.heard(window)
                )
            })
    }

    /// The window whose root is named `name`.
    fn window_named(&self, name: &str) -> AccessibilityWindowId {
        self.windows()
            .into_iter()
            .find(|window| {
                self.heard(*window)
                    .first()
                    .is_some_and(|root| root.name == name)
            })
            .unwrap_or_else(|| panic!("no window named {name:?}"))
    }
}

impl AccessibilityPlatform for Assistive {
    fn has_events(&self) -> bool {
        !self.0.lock().unwrap().events.is_empty()
    }

    fn take_events(&mut self) -> Vec<AccessibilityEvent> {
        std::mem::take(&mut self.0.lock().unwrap().events)
    }

    fn open_window(&mut self, window: AccessibilityWindowId) -> Box<dyn AccessibilityWindow> {
        let mut heard = self.0.lock().unwrap();
        heard.opened += 1;
        heard.windows.insert(
            window,
            HeardWindow {
                tree: None,
                updates: Vec::new(),
                focused: false,
            },
        );
        if heard.listening {
            heard.events.push(AccessibilityEvent::TreeRequested(window));
        }
        Box::new(AssistiveWindow {
            window,
            heard: self.clone(),
        })
    }
}

struct AssistiveWindow {
    window: AccessibilityWindowId,
    heard: Assistive,
}

impl AccessibilityWindow for AssistiveWindow {
    fn update(&mut self, build: &mut dyn FnMut() -> TreeUpdate) -> bool {
        let mut heard = self.heard.0.lock().unwrap();
        if !heard.listening {
            return false;
        }
        let update = build();
        let window = heard.windows.get_mut(&self.window).unwrap();
        window.updates.push(update.clone());
        match window.tree.as_mut() {
            Some(tree) => tree.update_and_process_changes(update, &mut NoChanges),
            None => window.tree = Some(ConsumerTree::new(update, window.focused)),
        }
        true
    }

    fn set_focused(&mut self, focused: bool) {
        let mut heard = self.heard.0.lock().unwrap();
        let window = heard.windows.get_mut(&self.window).unwrap();
        window.focused = focused;
        if let Some(tree) = window.tree.as_mut() {
            tree.update_host_focus_state_and_process_changes(focused, &mut NoChanges);
        }
    }
}

impl Drop for AssistiveWindow {
    fn drop(&mut self) {
        let mut heard = self.heard.0.lock().unwrap();
        heard.windows.remove(&self.window);
        heard.closed += 1;
    }
}

type RecordedActions = Arc<Mutex<Vec<(String, String, serde_json::Value)>>>;

/// A surface with a fixed semantic tree that records the element actions it
/// is handed.
struct SemanticComponent {
    surface_id: String,
    role: mesh_core_wayland::SurfaceRole,
    tree: WidgetNode,
    frame: FrameSnapshot,
    actions: RecordedActions,
}

impl types::ShellComponent for SemanticComponent {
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

    fn initial_visibility(&self) -> Option<bool> {
        Some(true)
    }

    fn semantic_frame(&self) -> Option<&FrameSnapshot> {
        Some(&self.frame)
    }

    fn last_widget_tree(&self) -> Option<&WidgetNode> {
        Some(&self.tree)
    }

    fn apply_element_action(
        &mut self,
        node_key: &str,
        action: &str,
        args: serde_json::Value,
    ) -> Option<Result<Vec<CoreRequest>, types::ComponentError>> {
        self.frame
            .node(&StableNodeIdentity::MeshKey(Arc::from(node_key)))?;
        self.actions
            .lock()
            .unwrap()
            .push((node_key.to_string(), action.to_string(), args));
        Some(Ok(Vec::new()))
    }
}

fn node(tag: &str, id: NodeId) -> WidgetNode {
    let mut node = WidgetNode::new(tag);
    node.id = id;
    node.set_mesh_key(format!("k{id}"));
    node.layout = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 40.0,
        height: 20.0,
    };
    node
}

fn labelled(tag: &str, id: NodeId, label: &str) -> WidgetNode {
    let mut node = node(tag, id);
    if tag == "button" {
        node.event_handlers.insert(
            "click".into(),
            mesh_core_elements::HandlerTarget::Root("press".into()),
        );
    }
    node.attributes.insert(Prop::AriaLabel, label.into());
    node
}

/// A surface root named `label`, as a manifest's accessibility label names it.
fn surface(id: NodeId, label: &str) -> WidgetNode {
    let mut root = node("surface", id);
    root.accessibility.label = Some(label.into());
    root
}

/// A surface named `label` holding a button, a collapsed disclosure trigger
/// and a slider.
fn panel(label: &str) -> WidgetNode {
    let mut root = surface(1, label);
    root.children.push(labelled("button", 2, "Mute"));
    let mut trigger = labelled("button", 3, "Mixer");
    trigger.attributes.insert(Prop::AriaExpanded, "false".into());
    root.children.push(trigger);
    // Named, but runs nothing when pressed.
    root.children.push(labelled("text", 5, "Idle"));
    let mut slider = labelled("slider", 4, "Volume");
    slider.attributes.insert(Prop::Value, "40".into());
    slider.attributes.insert(Prop::Min, "0".into());
    slider.attributes.insert(Prop::Max, "100".into());
    root.children.push(slider);
    root
}

fn register(
    shell: &mut Shell,
    surface_id: &str,
    role: mesh_core_wayland::SurfaceRole,
    tree: WidgetNode,
) -> RecordedActions {
    let actions = RecordedActions::default();
    let frame = FrameSnapshot::complete(&tree, 1, None).unwrap();
    shell.register_component(Box::new(SemanticComponent {
        surface_id: surface_id.into(),
        role,
        tree,
        frame,
        actions: actions.clone(),
    }));
    shell.components.last_mut().unwrap().mounted = true;
    actions
}

/// Replace the surface's tree with `tree`, as its next frame.
fn set_tree(shell: &mut Shell, surface_id: &str, tree: WidgetNode) {
    let runtime = shell
        .components
        .iter_mut()
        .find(|runtime| runtime.surface_id == surface_id)
        .unwrap();
    let previous = runtime.component.semantic_frame().unwrap().clone();
    let frame = FrameSnapshot::complete(&tree, previous.revision() + 1, Some(&previous)).unwrap();
    runtime.component = Box::new(SemanticComponent {
        surface_id: surface_id.into(),
        role: runtime.component.surface_role(),
        tree,
        frame,
        actions: RecordedActions::default(),
    });
}

fn listening_shell() -> (Shell, Assistive) {
    let mut shell = Shell::new();
    shell.presentation_engine = PresentationEngine::testing_with_popup_support(true);
    let assistive = Assistive::default();
    shell.set_accessibility_platform(Some(assistive.platform()));
    (shell, assistive)
}

/// A loop turn's accessibility work.
fn turn(shell: &mut Shell) {
    let mut requests = shell.dispatch_accessibility_events();
    shell.drain_requests(&mut requests).unwrap();
    shell.publish_accessibility();
}

/// Two turns: the first opens windows, the second answers their tree requests.
fn publish(shell: &mut Shell) {
    turn(shell);
    turn(shell);
}

fn apply(shell: &mut Shell, request: CoreRequest) {
    let mut emitted = shell.apply_request(request).unwrap();
    shell.drain_requests(&mut emitted).unwrap();
}

const LAYER: mesh_core_wayland::SurfaceRole = mesh_core_wayland::SurfaceRole::Layer;

#[test]
fn nothing_is_opened_or_converted_until_assistive_technology_listens() {
    let (mut shell, assistive) = listening_shell();
    register(&mut shell, "@test/bar", LAYER, panel("Bar"));

    publish(&mut shell);
    assert_eq!(assistive.opened(), 0);

    assistive.start_listening();
    publish(&mut shell);
    assert_eq!(assistive.opened(), 1);
    let window = assistive.window_named("Bar");
    assert_eq!(assistive.updates(window).len(), 1);
    let heard = assistive.heard(window);
    assert_eq!(heard[0].id, ACCESSIBILITY_WINDOW_NODE);
    assert_eq!(heard[0].role, Role::Window);
    assert_eq!(assistive.find(window, Role::Button, "Mute").id, 2);
    assert_eq!(assistive.find(window, Role::Slider, "Volume").number, Some(40.0));

    // A turn with no new frame sends nothing.
    publish(&mut shell);
    assert_eq!(assistive.updates(window).len(), 1);
}

#[test]
fn each_surface_is_its_own_window_and_a_hidden_one_has_none() {
    let (mut shell, assistive) = listening_shell();
    register(&mut shell, "@test/bar", LAYER, panel("Bar"));
    register(&mut shell, "@test/bar@HDMI-A-1", LAYER, panel("Bar on HDMI"));
    assistive.start_listening();
    publish(&mut shell);

    assert_eq!(assistive.windows().len(), 2);
    let second = assistive.window_named("Bar on HDMI");
    assert_eq!(assistive.find(second, Role::Button, "Mute").id, 2);

    apply(
        &mut shell,
        CoreRequest::HideSurface {
            surface_id: "@test/bar@HDMI-A-1".into(),
        },
    );
    shell.complete_due_surface_transitions().unwrap();
    assert!(!shell.surface_is_effectively_visible("@test/bar@HDMI-A-1"));
    publish(&mut shell);
    assert_eq!(assistive.windows().len(), 1);
    assert_eq!(assistive.closed(), 1);
    assistive.window_named("Bar");

    apply(
        &mut shell,
        CoreRequest::ShowSurface {
            surface_id: "@test/bar@HDMI-A-1".into(),
        },
    );
    publish(&mut shell);
    assert_eq!(assistive.windows().len(), 2);
    let reopened = assistive.window_named("Bar on HDMI");
    assert_ne!(reopened, second);
    assert_eq!(assistive.updates(reopened).len(), 1);
}

#[test]
fn requests_run_as_element_actions_on_published_nodes_only() {
    let (mut shell, assistive) = listening_shell();
    let actions = register(&mut shell, "@test/bar", LAYER, panel("Bar"));
    assistive.start_listening();
    publish(&mut shell);
    let window = assistive.window_named("Bar");

    assistive.ask(window, 2, AccessibilityAction::Click);
    assistive.ask(window, 2, AccessibilityAction::Focus);
    assistive.ask(window, 4, AccessibilityAction::SetNumber(65.0));
    assistive.ask(window, 4, AccessibilityAction::Increment);
    assistive.ask(window, 4, AccessibilityAction::Decrement);
    assistive.ask(window, 4, AccessibilityAction::SetText("12".into()));
    // Collapsing what is collapsed does nothing; expanding it opens it.
    assistive.ask(window, 3, AccessibilityAction::Collapse);
    assistive.ask(window, 3, AccessibilityAction::Expand);
    assistive.ask(window, 2, AccessibilityAction::Expand);
    assistive.ask(window, 4, AccessibilityAction::ScrollIntoView);
    // An action the node was not published with: a press on a node with
    // no handler, and a value for a button.
    assistive.ask(window, 5, AccessibilityAction::Click);
    assistive.ask(window, 2, AccessibilityAction::SetNumber(1.0));
    // A node that was never published, and a window that does not exist.
    assistive.ask(window, 999, AccessibilityAction::Click);
    assistive.ask(window + 50, 2, AccessibilityAction::Click);
    turn(&mut shell);

    assert_eq!(
        *actions.lock().unwrap(),
        vec![
            ("k2".to_string(), "click".to_string(), serde_json::json!([])),
            ("k2".to_string(), "focus".to_string(), serde_json::json!([])),
            ("k4".to_string(), "commit_value".to_string(), serde_json::json!([65.0])),
            ("k4".to_string(), "step".to_string(), serde_json::json!([1])),
            (
                "k4".to_string(),
                "step".to_string(),
                serde_json::json!([-1])
            ),
            (
                "k4".to_string(),
                "commit_value".to_string(),
                serde_json::json!(["12"])
            ),
            (
                "k3".to_string(),
                "expand".to_string(),
                serde_json::json!([])
            ),
            (
                "k4".to_string(),
                "scroll_into_view".to_string(),
                serde_json::json!([])
            ),
        ]
    );
}

#[test]
fn a_new_frame_sends_only_what_changed_and_a_removed_focus_falls_to_the_window() {
    let (mut shell, assistive) = listening_shell();
    register(&mut shell, "@test/bar", LAYER, panel("Bar"));
    shell.keyboard_focus_surface = Some("@test/bar".into());
    assistive.start_listening();
    publish(&mut shell);
    let window = assistive.window_named("Bar");
    assert!(assistive.window_focused(window));

    let mut tree = panel("Bar");
    tree.children[3].attributes.insert(Prop::Value, "55".into());
    tree.children[3].state.set(NodeState::FOCUSED, true);
    set_tree(&mut shell, "@test/bar", tree);
    turn(&mut shell);

    let updates = assistive.updates(window);
    assert_eq!(updates.len(), 2);
    let ids: Vec<u64> = updates[1].nodes.iter().map(|(id, _)| id.0).collect();
    assert_eq!(ids, vec![4]);
    assert!(updates[1].tree.is_none());
    let slider = assistive.find(window, Role::Slider, "Volume");
    assert_eq!(slider.number, Some(55.0));
    assert!(slider.focused);

    let mut tree = panel("Bar");
    tree.children.remove(3);
    set_tree(&mut shell, "@test/bar", tree);
    turn(&mut shell);

    let heard = assistive.heard(window);
    assert!(heard.iter().all(|node| node.id != 4), "{heard:#?}");
    assert!(heard[0].focused, "focus fell back to the window: {heard:#?}");
}

#[test]
fn the_window_of_the_surface_holding_the_keyboard_is_the_focused_one() {
    let (mut shell, assistive) = listening_shell();
    register(&mut shell, "@test/bar", LAYER, panel("Bar"));
    register(&mut shell, "@test/launcher", LAYER, panel("Launcher"));
    assistive.start_listening();
    publish(&mut shell);
    let bar = assistive.window_named("Bar");
    let launcher = assistive.window_named("Launcher");
    assert!(!assistive.window_focused(bar));

    shell.keyboard_focus_surface = Some("@test/launcher".into());
    turn(&mut shell);
    assert!(assistive.window_focused(launcher));
    assert!(!assistive.window_focused(bar));

    shell.keyboard_focus_surface = None;
    turn(&mut shell);
    assert!(!assistive.window_focused(launcher));
}

#[test]
fn a_locked_session_publishes_only_the_lock_screen() {
    use crate::shell::session_lock::{LockPhase, LockUser, SessionLockAuthority, TestAuthenticator};
    use mesh_core_presentation::SessionLockEvent;

    let (mut shell, assistive) = listening_shell();
    shell.session_lock = SessionLockAuthority::new(
        Arc::new(TestAuthenticator::accepting("pw")),
        LockUser {
            name: "tester".into(),
            ..LockUser::default()
        },
    );
    let bar_actions = register(&mut shell, "@test/bar", LAYER, panel("Bar"));
    let mut lock_tree = surface(10, "Locked");
    let mut password = labelled("input", 11, "Password");
    password.attributes.insert(Prop::Type, "password".into());
    password.attributes.insert(Prop::Value, "hunter2".into());
    lock_tree.children.push(password);
    lock_tree.children.push(labelled("button", 12, "Unlock"));
    let lock_actions = register(
        &mut shell,
        "@test/lock",
        mesh_core_wayland::SurfaceRole::Lock,
        lock_tree,
    );
    assistive.start_listening();
    publish(&mut shell);
    assert_eq!(assistive.windows().len(), 1, "the lock screen is not shown yet");
    let bar = assistive.window_named("Bar");

    apply(&mut shell, CoreRequest::LockSession);
    shell
        .presentation_engine
        .testing_answer_session_lock(SessionLockEvent::Locked);
    shell.sync_session_lock().unwrap();
    assert_eq!(shell.session_lock.phase(), LockPhase::Locked);
    // Asked before the lock is seen by the publisher; must not reach the bar.
    assistive.ask(bar, 2, AccessibilityAction::Click);
    publish(&mut shell);

    assert!(bar_actions.lock().unwrap().is_empty());
    assert_eq!(assistive.windows().len(), 1);
    let lock = assistive.window_named("Locked");
    assert_eq!(assistive.find(lock, Role::PasswordInput, "Password").value, None);
    assert!(
        !format!("{:?}", assistive.updates(lock)).contains("hunter2"),
        "a password is never published"
    );
    let unlock = assistive.find(lock, Role::Button, "Unlock");
    assistive.ask(lock, unlock.id, AccessibilityAction::Click);
    turn(&mut shell);
    assert_eq!(lock_actions.lock().unwrap().len(), 1);
}

#[test]
fn every_window_closes_when_listening_stops_and_reopens_when_it_resumes() {
    let (mut shell, assistive) = listening_shell();
    let actions = register(&mut shell, "@test/bar", LAYER, panel("Bar"));
    assistive.start_listening();
    publish(&mut shell);
    let window = assistive.window_named("Bar");

    assistive.stop_listening();
    assistive.ask(window, 2, AccessibilityAction::Click);
    publish(&mut shell);
    assert!(assistive.windows().is_empty());
    assert!(actions.lock().unwrap().is_empty());

    assistive.start_listening();
    publish(&mut shell);
    let reopened = assistive.window_named("Bar");
    assert_eq!(assistive.updates(reopened).len(), 1);
    assert!(assistive.updates(reopened)[0].tree.is_some());
}

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}

fn audio_services(percent: u32) -> MountOptions {
    let mut state = serde_json::Map::new();
    state.insert("percent".into(), serde_json::json!(percent));
    state.insert("muted".into(), serde_json::json!(false));
    MountOptions {
        services: BTreeMap::from([("mesh.audio".to_string(), state)]),
        ..MountOptions::default()
    }
}

#[test]
fn a_shipped_widget_is_heard_and_its_button_runs_its_handler() {
    let _lock = settings_env_lock();
    let root = repository();
    let mut harness = ComponentHarness::mount(
        &root.join("config/module.json"),
        &root.join("modules/frontend/volume-widget"),
        "@mesh/volume-widget",
        &audio_services(30),
    )
    .unwrap();
    let assistive = Assistive::default();
    harness.publish_accessibility_to(assistive.platform());
    harness.accessibility_turn().unwrap();
    assert_eq!(assistive.opened(), 0);

    assistive.start_listening();
    harness.accessibility_turn().unwrap();
    harness.accessibility_turn().unwrap();
    let window = assistive.windows()[0];
    let button = assistive.find(window, Role::Button, "Volume");
    assert!(button.name.contains("30"), "{button:?}");

    assistive.ask(window, button.id, AccessibilityAction::Click);
    harness.accessibility_turn().unwrap();
    let calls = harness.calls();
    assert_eq!(calls.len(), 1, "{calls:#?}");
    assert_eq!(calls[0].source_module_id, "@mesh/volume-widget");
    assert_eq!(calls[0].method, "set_muted");
    assert_eq!(calls[0].status, "completed");

    // A level change renames the button without sending the tree again.
    let sent = assistive.updates(window).len();
    let mut state = serde_json::Map::new();
    state.insert("percent".into(), serde_json::json!(31));
    harness.set_service_state("mesh.audio", state).unwrap();
    harness.accessibility_turn().unwrap();
    let updates = assistive.updates(window);
    assert!(updates.len() > sent, "the rename was published");
    assert!(updates[sent..].iter().all(|update| update.tree.is_none()));
    assert!(
        assistive.find(window, Role::Button, "Volume").name.contains("31"),
        "{:#?}",
        assistive.heard(window)
    );
}

#[test]
fn an_open_popover_is_heard_inside_its_owner_and_leaves_when_it_closes() {
    let _lock = settings_env_lock();
    let root = repository();
    let mut harness = ComponentHarness::mount(
        &root.join("config/module.json"),
        &root.join("modules/frontend/volume-widget"),
        "@mesh/volume-widget",
        &audio_services(40),
    )
    .unwrap();
    let assistive = Assistive::default();
    harness.publish_accessibility_to(assistive.platform());
    assistive.start_listening();
    harness.accessibility_turn().unwrap();
    harness.accessibility_turn().unwrap();
    let window = assistive.windows()[0];
    assert!(
        assistive.heard(window).iter().all(|node| node.role != Role::Slider),
        "the closed popover is not published"
    );

    let button = harness
        .query_all(&ElementQuery {
            reference: Some("volumeButton".into()),
            ..ElementQuery::default()
        })
        .pop()
        .unwrap();
    harness
        .pointer(
            button.rect.x + button.rect.width / 2.0,
            button.rect.y + button.rect.height / 2.0,
            PointerAction::Move,
        )
        .unwrap();
    harness.advance(std::time::Duration::from_millis(800)).unwrap();
    assert_eq!(harness.popups().len(), 1, "hovering opens the popover");
    harness.accessibility_turn().unwrap();

    assert_eq!(assistive.windows(), vec![window], "no window of its own");
    let slider = assistive.find(window, Role::Slider, "Volume");
    assert_eq!(slider.number, Some(40.0));
    assert_eq!(
        assistive.find(window, Role::Button, "Volume").expanded,
        Some(true)
    );

    // A configure can slide or flip the popup without a new component frame.
    let popup = &harness.popups()[0].surface;
    let (shell, _, _) = harness.accessibility_parts();
    let (x, y) = shell
        .presentation_engine
        .placed_popup(popup)
        .unwrap()
        .position;
    shell
        .presentation_engine
        .testing_set_popup_position(popup, (x + 37, y - 54));
    shell.publish_accessibility();
    let moved = assistive.find(window, Role::Slider, "Volume");
    assert_eq!(moved.id, slider.id);
    let before = slider.bounds.unwrap();
    let after = moved.bounds.unwrap();
    assert!((after.x0 - before.x0 - 37.0).abs() < 0.01);
    assert!((after.y0 - before.y0 + 54.0).abs() < 0.01);
    assert_eq!(
        (after.width(), after.height()),
        (before.width(), before.height())
    );

    assistive.ask(window, slider.id, AccessibilityAction::SetNumber(65.0));
    harness.accessibility_turn().unwrap();
    let calls = harness.calls();
    assert_eq!(calls.len(), 1, "{calls:#?}");
    assert_eq!(calls[0].interface, "mesh.audio");
    assert_eq!(calls[0].status, "completed");

    harness.pointer_leave(None).unwrap();
    // The hover bridge and the popup's teardown run on the wall clock.
    for _ in 0..100 {
        if harness.popups().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
        harness.advance(std::time::Duration::from_millis(32)).unwrap();
    }
    assert!(harness.popups().is_empty(), "leaving closes the popover");
    harness.accessibility_turn().unwrap();
    assert!(
        assistive.heard(window).iter().all(|node| node.role != Role::Slider),
        "{:#?}",
        assistive.heard(window)
    );
}

#[test]
fn a_screen_reader_toggles_a_switch_and_edits_a_text_field() {
    let _lock = settings_env_lock();
    let root = repository();
    let mut harness = ComponentHarness::mount(
        &root.join("config/module.json"),
        &root.join("modules/frontend/settings"),
        "@mesh/settings",
        &MountOptions {
            width: Some(1200),
            ..MountOptions::default()
        },
    )
    .unwrap();
    harness
        .advance(std::time::Duration::from_millis(300))
        .unwrap();
    let assistive = Assistive::default();
    harness.publish_accessibility_to(assistive.platform());
    assistive.start_listening();
    harness.accessibility_turn().unwrap();
    harness.accessibility_turn().unwrap();
    let window = assistive.windows()[0];

    let search = assistive.find(window, Role::TextInput, "Search");
    for action in [
        AccessibilityAction::Focus,
        AccessibilityAction::SetText("blue sky".into()),
        AccessibilityAction::SetSelection {
            anchor: 0,
            focus: 4,
        },
    ] {
        assistive.ask(window, search.id, action);
        harness.accessibility_turn().unwrap();
    }
    let selection = assistive
        .updates(window)
        .iter()
        .rev()
        .flat_map(|update| &update.nodes)
        .find(|(id, _)| id.0 == search.id)
        .and_then(|(_, node)| node.text_selection().copied())
        .expect("the selection is published");
    assert_eq!(selection.anchor.character_index, 0);
    assert_eq!(selection.focus.character_index, 4);

    assistive.ask(
        window,
        search.id,
        AccessibilityAction::ReplaceSelection("clear".into()),
    );
    harness.accessibility_turn().unwrap();
    let field = assistive.find(window, Role::TextInput, "Search");
    assert_eq!(field.value.as_deref(), Some("clear sky"));

    assistive.ask(
        window,
        search.id,
        AccessibilityAction::SetText(String::new()),
    );
    harness.accessibility_turn().unwrap();
    let tab = assistive.find(window, Role::Tab, "Accessibility");
    assistive.ask(window, tab.id, AccessibilityAction::Click);
    harness.accessibility_turn().unwrap();
    harness
        .advance(std::time::Duration::from_millis(300))
        .unwrap();
    harness.accessibility_turn().unwrap();
    let motion = assistive.find(window, Role::Switch, "Reduce motion");
    assistive.ask(window, motion.id, AccessibilityAction::Click);
    harness.accessibility_turn().unwrap();
    let calls = harness.calls();
    let call = calls.last().expect("the switch wrote its setting");
    assert_eq!(call.interface, "mesh.settings");
    assert_eq!(call.method, "set_reduced_motion");
}

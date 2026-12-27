//! Publishes each presented surface's semantic tree to assistive technology
//! and routes the actions it requests back into the owning component.
//!
//! Nothing here runs until the platform reports that assistive technology is
//! listening: no window is opened and no tree is converted before that, and
//! every window is dropped again when it stops. While it listens, a surface
//! whose frame did not change costs one revision comparison per loop turn.

use super::Shell;
use super::types::{ComponentRuntime, SourcedRequest};
use mesh_core_frontend_shell_adapter::ChildSurfaceKind;
use mesh_core_elements::{FrameSnapshot, StableNodeIdentity};
use mesh_core_presentation::PresentationEngine;
use mesh_core_presentation::accessibility::{
    AccessibilityAction, AccessibilityEvent, AccessibilityPlatform, AccessibilityWindow,
    AccessibilityWindowId,
};
use mesh_core_render::{AccessKitAction, AccessKitTreePublisher, PromotedSubtree, SemanticSource};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

pub(in crate::shell) struct AccessibilityPublisher {
    platform: Box<dyn AccessibilityPlatform>,
    /// Whether assistive technology is listening.
    active: bool,
    next_window: AccessibilityWindowId,
    windows: HashMap<String, PublishedWindow>,
    surfaces: HashMap<AccessibilityWindowId, String>,
}

struct PublishedWindow {
    handle: Box<dyn AccessibilityWindow>,
    tree: AccessKitTreePublisher,
    /// The platform asked for a complete tree and has not been given one.
    wants_tree: bool,
    /// The platform holds the tree `tree` mirrors.
    live: bool,
    focused: bool,
}

impl AccessibilityPublisher {
    pub(in crate::shell) fn new(platform: Box<dyn AccessibilityPlatform>) -> Self {
        Self {
            platform,
            active: false,
            next_window: 1,
            windows: HashMap::new(),
            surfaces: HashMap::new(),
        }
    }

    fn close_all(&mut self) {
        self.windows.clear();
        self.surfaces.clear();
    }

    fn window_for(&mut self, surface_id: &str) -> &mut PublishedWindow {
        if !self.windows.contains_key(surface_id) {
            let id = self.next_window;
            self.next_window += 1;
            self.surfaces.insert(id, surface_id.to_string());
            self.windows.insert(
                surface_id.to_string(),
                PublishedWindow {
                    handle: self.platform.open_window(id),
                    tree: AccessKitTreePublisher::new(),
                    wants_tree: false,
                    live: false,
                    focused: false,
                },
            );
        }
        self.windows
            .get_mut(surface_id)
            .expect("inserted when absent")
    }
}

impl PublishedWindow {
    fn publish(&mut self, source: &SemanticSource<'_>) {
        let Self {
            handle,
            tree,
            wants_tree,
            live,
            ..
        } = self;
        if *wants_tree {
            if handle.update(&mut || tree.full_update(source)) {
                *wants_tree = false;
                *live = true;
            }
        } else if *live
            && let Some(update) = tree.incremental_update(source)
        {
            let mut update = Some(update);
            let applied = handle.update(&mut || update.take().expect("an update is applied once"));
            if !applied {
                // The platform dropped its tree; it asks again if it wants one.
                *live = false;
                *tree = AccessKitTreePublisher::new();
            }
        }
    }
}

/// The element action that carries out `action`, and the AccessKit action a
/// node must have been published with for the request to be honoured.
fn element_action(
    action: &AccessibilityAction,
) -> (AccessKitAction, &'static str, serde_json::Value) {
    use serde_json::json;
    match action {
        AccessibilityAction::Click => (AccessKitAction::Click, "click", json!([])),
        AccessibilityAction::Focus => (AccessKitAction::Focus, "focus", json!([])),
        AccessibilityAction::Blur => (AccessKitAction::Focus, "blur", json!([])),
        // A node offers only the one of these that would change its state.
        AccessibilityAction::Expand => (AccessKitAction::Expand, "expand", json!([])),
        AccessibilityAction::Collapse => (AccessKitAction::Collapse, "collapse", json!([])),
        AccessibilityAction::Increment => (AccessKitAction::Increment, "step", json!([1])),
        AccessibilityAction::Decrement => (AccessKitAction::Decrement, "step", json!([-1])),
        AccessibilityAction::SetText(text) => {
            (AccessKitAction::SetValue, "commit_value", json!([text]))
        }
        AccessibilityAction::SetNumber(number) => {
            (AccessKitAction::SetValue, "commit_value", json!([number]))
        }
        AccessibilityAction::SetSelection { anchor, focus } => (
            AccessKitAction::SetTextSelection,
            "select_text",
            json!([anchor, focus]),
        ),
        AccessibilityAction::ReplaceSelection(text) => (
            AccessKitAction::ReplaceSelectedText,
            "replace_selection",
            json!([text]),
        ),
        AccessibilityAction::ScrollIntoView => {
            (AccessKitAction::ScrollIntoView, "scroll_into_view", json!([]))
        }
    }
}

/// The owner's open popovers and promoted windows, as they sit in its live
/// tree. A node the live tree no longer holds at the frame's path is left
/// out until the next frame.
fn promoted_subtrees<'a>(
    runtime: &'a ComponentRuntime,
    frame: &FrameSnapshot,
    presentation: &PresentationEngine,
) -> Vec<PromotedSubtree<'a>> {
    if runtime.children.is_empty() {
        return Vec::new();
    }
    let Some(tree) = runtime.component.last_widget_tree() else {
        return Vec::new();
    };
    runtime
        .children
        .iter()
        .filter_map(|child| {
            let window = match child.kind {
                ChildSurfaceKind::Popover => false,
                ChildSurfaceKind::Window => true,
                // Painted on a child surface but still part of the owner's
                // semantic tree (overflow), or already its trigger's
                // description (tooltip).
                ChildSurfaceKind::Overflow | ChildSurfaceKind::Tooltip => return None,
            };
            let identity = StableNodeIdentity::MeshKey(Arc::from(child.node_key.as_str()));
            let id = frame.node(&identity)?.id();
            let (_, root) = frame.live_nodes(tree, [&id], || {})?.pop()?;
            let origin = if window {
                (0.0, 0.0)
            } else {
                // While a reposition waits for its configure, use the
                // content origin from the last frame.
                let (x, y) = presentation
                    .placed_popup(&child.target.surface_id)
                    .map(|placed| placed.position)
                    .or_else(|| root.placed_popup().map(|placed| placed.position))
                    .unwrap_or((child.anchor_rect.0, child.anchor_rect.1));
                (x as f32, y as f32)
            };
            Some(PromotedSubtree {
                root,
                offset: (origin.0 - root.layout.x, origin.1 - root.layout.y),
            })
        })
        .collect()
}

impl Shell {
    /// Publish accessibility trees through `platform`.
    pub(in crate::shell) fn set_accessibility_platform(
        &mut self,
        platform: Option<Box<dyn AccessibilityPlatform>>,
    ) {
        self.accessibility = platform.map(AccessibilityPublisher::new);
    }

    /// Take in what assistive technology asked for since the last turn and
    /// return the requests its actions produced. An action runs through the
    /// component's element-action path, so the element's own handlers and the
    /// capability checks on what they request apply as they do to input.
    pub(in crate::shell) fn dispatch_accessibility_events(&mut self) -> VecDeque<SourcedRequest> {
        let mut requests = VecDeque::new();
        let Some(publisher) = self.accessibility.as_mut() else {
            return requests;
        };
        if !publisher.platform.has_events() {
            return requests;
        }
        let mut actions = Vec::new();
        for event in publisher.platform.take_events() {
            match event {
                AccessibilityEvent::Activated => publisher.active = true,
                AccessibilityEvent::Deactivated => {
                    publisher.active = false;
                    publisher.close_all();
                }
                AccessibilityEvent::TreeRequested(window) => {
                    if let Some(window) = publisher
                        .surfaces
                        .get(&window)
                        .and_then(|surface| publisher.windows.get_mut(surface))
                    {
                        window.wants_tree = true;
                    }
                }
                AccessibilityEvent::TreeDropped(window) => {
                    if let Some(window) = publisher
                        .surfaces
                        .get(&window)
                        .and_then(|surface| publisher.windows.get_mut(surface))
                    {
                        window.wants_tree = false;
                        window.live = false;
                        window.tree = AccessKitTreePublisher::new();
                    }
                }
                AccessibilityEvent::Action {
                    window,
                    node,
                    action,
                } => {
                    // Only what the platform was shown can be asked for: a
                    // published node, and an action it was published with.
                    let (offered, name, args) = element_action(&action);
                    let surface = publisher.surfaces.get(&window).filter(|surface| {
                        publisher.windows.get(*surface).is_some_and(|published| {
                            published.live && published.tree.offers(node, offered)
                        })
                    });
                    if let Some(surface) = surface {
                        actions.push((surface.clone(), node, name, args));
                    }
                }
            }
        }
        for (surface_id, node, name, args) in actions {
            let Some(index) = self
                .components
                .iter()
                .position(|runtime| runtime.surface_id == surface_id)
            else {
                continue;
            };
            if !self.accessibility_publishes(index) {
                continue;
            }
            // Any session process may drive the accessibility bus, so it can
            // move focus in the authentication and automation consent dialogs
            // but never press their buttons. Assistive technology users answer
            // with the keyboard.
            if self.answers_only_to_input(index) && name != "focus" {
                tracing::info!(action = name, "refused an accessibility action on a protected dialog");
                continue;
            }
            let runtime = &mut self.components[index];
            let Some(key) = runtime
                .component
                .semantic_frame()
                .and_then(|frame| frame.node_by_id(node))
                .and_then(|node| node.identity().mesh_key())
                .map(str::to_owned)
            else {
                continue;
            };
            let origin = runtime.effect_origin();
            match runtime.component.apply_element_action(&key, name, args) {
                Some(Ok(produced)) => requests.extend(origin.attribute(produced)),
                Some(Err(error)) => self.contain_component_failure(index, "callback", &error),
                None => {}
            }
        }
        requests
    }

    /// Whether the component's surface is one assistive technology may read
    /// and act on now: mounted, shown and, while the session is locked, part
    /// of the lock screen.
    pub(in crate::shell) fn accessibility_publishes(&self, index: usize) -> bool {
        let runtime = &self.components[index];
        runtime.mounted
            && !runtime.quarantined
            && runtime.parent.popup_parent_surface.is_none()
            && self.surface_is_effectively_visible(&runtime.surface_id)
            && (!self.session_lock.phase().is_held()
                || runtime.component.surface_role() == mesh_core_wayland::SurfaceRole::Lock)
    }

    /// Bring the published trees up to the frames just rendered: open a
    /// window for each surface that became readable, close those that are
    /// not, and send each open one the nodes that changed.
    pub(in crate::shell) fn publish_accessibility(&mut self) {
        if !self
            .accessibility
            .as_ref()
            .is_some_and(|publisher| publisher.active)
        {
            return;
        }
        let Some(mut publisher) = self.accessibility.take() else {
            return;
        };
        let mut open = HashSet::new();
        for index in 0..self.components.len() {
            if !self.accessibility_publishes(index) {
                continue;
            }
            let runtime = &self.components[index];
            let Some(frame) = runtime.component.semantic_frame() else {
                continue;
            };
            open.insert(runtime.surface_id.clone());
            let window = publisher.window_for(&runtime.surface_id);
            let focused = self.keyboard_focus_surface.as_deref().is_some_and(|focus| {
                runtime
                    .targets()
                    .any(|target| target.surface_id.as_str() == focus)
            });
            if window.focused != focused {
                window.focused = focused;
                window.handle.set_focused(focused);
            }
            if !window.wants_tree && !window.live {
                continue;
            }
            let promoted = promoted_subtrees(runtime, frame, &self.presentation_engine);
            let window_label = frame
                .root()
                .semantic()
                .and_then(|root| root.info.label.as_deref())
                .filter(|label| !label.is_empty())
                .unwrap_or_else(|| runtime.component.id());
            window.publish(&SemanticSource {
                snapshot: frame,
                promoted: &promoted,
                window_label,
            });
        }
        if publisher.windows.len() != open.len() {
            publisher
                .windows
                .retain(|surface_id, _| open.contains(surface_id));
            let windows = &publisher.windows;
            publisher
                .surfaces
                .retain(|_, surface_id| windows.contains_key(surface_id));
        }
        self.accessibility = Some(publisher);
    }
}

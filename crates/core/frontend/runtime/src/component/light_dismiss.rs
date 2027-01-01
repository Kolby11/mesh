//! `light-dismiss={condition}`: while true, an interaction outside the element
//! fires its `dismiss` event ([elements guide](../../../../../../docs/frontend/elements.md#light-dismiss)).
//!
//! "Outside" spans surfaces. A press in the element's own surface or its
//! popovers is judged by the event path; presses on another component's
//! surface and outside the shell are reported by the shell.

use super::*;
use mesh_core_elements::Prop;

#[derive(Debug)]
struct LightDismissal {
    key: String,
    /// Popovers declared inside the element. Their input arrives with a tree
    /// of its own, whose event path does not reach the element.
    popovers: Vec<String>,
    /// `dismiss` already fired for the current interaction. A press beyond the
    /// surface can reach it both as a pointer event and as a shell report.
    fired: bool,
}

/// Elements of one surface whose `light-dismiss` is currently true.
#[derive(Debug, Default)]
pub(super) struct LightDismissals {
    entries: Vec<LightDismissal>,
}

impl LightDismissals {
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn refresh(&mut self, elements: &[&WidgetNode], popovers: &[&WidgetNode]) {
        let previous = std::mem::take(&mut self.entries);
        self.entries = elements
            .iter()
            .filter_map(|element| {
                let key = element.mesh_key()?.to_owned();
                Some(LightDismissal {
                    popovers: popovers
                        .iter()
                        .filter_map(|popover| popover.mesh_key())
                        .filter(|popover| find_node_by_key(element, popover).is_some())
                        .map(str::to_owned)
                        .collect(),
                    fired: previous
                        .iter()
                        .any(|entry| entry.key == key && entry.fired),
                    key,
                })
            })
            .collect();
    }

    /// Start a new press: the elements it lands outside of, given the event
    /// path under the pointer.
    fn pressed(&mut self, path: &[String]) -> Vec<String> {
        for entry in &mut self.entries {
            entry.fired = !path
                .iter()
                .any(|key| *key == entry.key || entry.popovers.contains(key));
        }
        self.entries
            .iter()
            .filter(|entry| entry.fired)
            .map(|entry| entry.key.clone())
            .collect()
    }

    fn interacted_outside_shell(&mut self) -> Vec<String> {
        self.entries
            .iter_mut()
            .filter(|entry| !entry.fired)
            .map(|entry| {
                entry.fired = true;
                entry.key.clone()
            })
            .collect()
    }
}

pub(super) fn is_light_dismissible(node: &WidgetNode) -> bool {
    node.attributes
        .get_value(Prop::LightDismiss)
        .is_some_and(|value| value.legacy_bool())
}

/// Elements with a `presswithin` handler around the press at `path`, innermost
/// first. Descendants count too: the path of a press in a popover starts at
/// the popover, so its ancestors are found only through the surface tree.
fn collect_pressed_within<'a>(
    node: &'a WidgetNode,
    path: &[String],
    out: &mut Vec<&'a WidgetNode>,
) -> bool {
    let mut within = node
        .mesh_key()
        .is_some_and(|key| path.iter().any(|entry| entry == key));
    for child in &node.children {
        within |= collect_pressed_within(child, path, out);
    }
    if within && node.event_handlers.contains_key("presswithin") {
        out.push(node);
    }
    within
}

impl FrontendSurfaceComponent {
    /// Tell the elements around a primary press at the current event path,
    /// whatever the press lands on. `tree` is the whole surface tree.
    pub(super) fn press_within(
        &mut self,
        tree: &WidgetNode,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let mut pressed = Vec::new();
        collect_pressed_within(tree, &self.hovered_event_path, &mut pressed);
        let mut requests = Vec::new();
        for node in pressed {
            let event = serde_json::json!({ "type": "presswithin" });
            requests.extend(self.call_resolved_node_handler(node, "presswithin", &[event])?);
        }
        Ok(requests)
    }

    /// Handle a primary press at the current event path. `tree` is the whole
    /// surface tree, also for a press in one of its popovers.
    pub(super) fn light_dismiss_pressed(
        &mut self,
        tree: &WidgetNode,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if self.light_dismissals.is_empty() {
            return Ok(Vec::new());
        }
        let keys = self.light_dismissals.pressed(&self.hovered_event_path);
        self.fire_dismiss(tree, keys, "outside")
    }

    /// Handle a press on another component's surface.
    pub(super) fn light_dismiss_pressed_elsewhere(
        &mut self,
        tree: &WidgetNode,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let keys = self.light_dismissals.pressed(&[]);
        self.fire_dismiss(tree, keys, "outside")
    }

    /// Handle an interaction outside the shell.
    pub(super) fn light_dismiss_outside_shell(
        &mut self,
        tree: &WidgetNode,
        focus_left: bool,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let keys = self.light_dismissals.interacted_outside_shell();
        self.fire_dismiss(tree, keys, if focus_left { "focus" } else { "outside" })
    }

    /// Handle Escape on active light-dismissible containers.
    pub(super) fn light_dismiss_escape(
        &mut self,
        tree: &WidgetNode,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let keys: Vec<String> = self
            .light_dismissals
            .entries
            .iter()
            .map(|entry| entry.key.clone())
            .collect();
        self.fire_dismiss(tree, keys, "escape")
    }

    fn fire_dismiss(
        &mut self,
        tree: &WidgetNode,
        keys: Vec<String>,
        reason: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let mut requests = Vec::new();
        for key in keys {
            let Some(node) = find_node_by_key(tree, &key) else {
                continue;
            };
            let event = serde_json::json!({ "type": "dismiss", "reason": reason });
            requests.extend(self.call_resolved_node_handler(node, "dismiss", &[event])?);
        }
        Ok(requests)
    }
}

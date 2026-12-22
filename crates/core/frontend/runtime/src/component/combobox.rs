//! Editable combobox: a text input whose `aria-controls` names a listbox
//! ([elements guide](../../../../../../docs/frontend/elements.md#combobox)).
//!
//! Focus never leaves the input, so typing and composition keep working. The
//! option the keys act on is only pointed at: it is held by key, survives
//! results that arrive while it is still listed, and is published as the
//! input's active descendant.

use super::*;
use disclosure::DisclosureReason;
use mesh_core_elements::{AccessibilityRole, NodeEligibility, Prop};

/// The focused combobox as of the last painted tree, plus its active option.
#[derive(Debug, Default)]
pub(super) struct ComboboxState {
    input: Option<String>,
    listbox: Option<String>,
    popup: Option<String>,
    active: Option<String>,
    /// An arrow key asked for the first (`false`) or last (`true`) option
    /// before the popup or its results were there.
    awaited_edge: Option<bool>,
}

struct Combobox<'a> {
    input: &'a WidgetNode,
    listbox: Option<&'a WidgetNode>,
    /// The nearest element with `open` around the listbox. Without one the
    /// listbox is always open.
    popup: Option<&'a WidgetNode>,
}

impl Combobox<'_> {
    fn is_open(&self) -> bool {
        match self.popup {
            Some(popup) => is_open(popup),
            None => self.listbox.is_some(),
        }
    }

    fn options(&self) -> Vec<&WidgetNode> {
        let mut options = Vec::new();
        if let Some(listbox) = self.listbox.filter(|_| self.is_open()) {
            collect_options(listbox, NodeEligibility::ROOT, &mut options);
        }
        options
    }
}

fn is_open(node: &WidgetNode) -> bool {
    node.attributes
        .get_value(Prop::Open)
        .is_some_and(|value| value.legacy_bool())
}

fn has_role(node: &WidgetNode, role: AccessibilityRole) -> bool {
    [Prop::AriaRole, Prop::Role]
        .into_iter()
        .find_map(|name| node.attributes.get(name))
        .is_some_and(|authored| AccessibilityRole::from_name(authored) == role)
}

fn collect_options<'a>(
    node: &'a WidgetNode,
    parent: NodeEligibility,
    options: &mut Vec<&'a WidgetNode>,
) {
    let policy = parent.child(node);
    if !policy.is_visible() || policy.is_disabled() {
        return;
    }
    if has_role(node, AccessibilityRole::Option) && node.mesh_key().is_some() {
        options.push(node);
        return;
    }
    for child in &node.children {
        collect_options(child, policy, options);
    }
}

fn find_role(node: &WidgetNode, role: AccessibilityRole) -> Option<&WidgetNode> {
    if has_role(node, role.clone()) {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| find_role(child, role.clone()))
}

/// Extends `path` from `node` down to the element `reference` names.
fn path_to_reference<'a>(
    node: &'a WidgetNode,
    reference: &str,
    path: &mut Vec<&'a WidgetNode>,
) -> bool {
    path.push(node);
    if disclosure::node_matches_reference(node, reference)
        || node
            .children
            .iter()
            .any(|child| path_to_reference(child, reference, path))
    {
        return true;
    }
    path.pop();
    false
}

fn resolve<'a>(tree: &'a WidgetNode, input_key: &str) -> Option<Combobox<'a>> {
    let input = find_node_by_key(tree, input_key)?;
    if input.tag != "input" || !has_role(input, AccessibilityRole::Combobox) {
        return None;
    }
    let mut path = Vec::new();
    let controlled = input
        .attributes
        .get(Prop::AriaControls)
        .and_then(|references| references.split_whitespace().next())
        .is_some_and(|reference| path_to_reference(tree, reference, &mut path));
    if !controlled {
        return Some(Combobox {
            input,
            listbox: None,
            popup: None,
        });
    }
    let target = path[path.len() - 1];
    let popup = path
        .iter()
        .rev()
        .take_while(|node| {
            node.mesh_key()
                .is_none_or(|key| !input::focus_is_within(input_key, key))
        })
        .find(|node| node.attributes.contains_key(Prop::Open))
        .copied();
    Some(Combobox {
        input,
        listbox: find_role(target, AccessibilityRole::Listbox),
        popup,
    })
}

impl FrontendSurfaceComponent {
    /// Follow the painted tree: which combobox has the focus, and whether its
    /// active option is still listed.
    pub(super) fn refresh_combobox(&mut self, tree: &WidgetNode) {
        let combobox = self
            .focused_key
            .as_deref()
            .and_then(|key| resolve(tree, key));
        let Some(combobox) = combobox else {
            self.combobox = ComboboxState::default();
            self.point_at_option(None);
            return;
        };
        let key =
            |node: Option<&WidgetNode>| node.and_then(WidgetNode::mesh_key).map(str::to_owned);
        let input = key(Some(combobox.input));
        if self.combobox.input != input {
            self.combobox = ComboboxState {
                input,
                ..Default::default()
            };
        }
        self.combobox.listbox = key(combobox.listbox);
        self.combobox.popup = key(combobox.popup);
        let options = combobox.options();
        let kept = self.combobox.active.clone().filter(|active| {
            options
                .iter()
                .any(|option| option.mesh_key() == Some(active))
        });
        let awaited = match self.combobox.awaited_edge {
            Some(backward) => {
                let edge = if backward {
                    options.last()
                } else {
                    options.first()
                };
                key(edge.copied())
            }
            None => None,
        };
        if awaited.is_some() {
            self.combobox.awaited_edge = None;
        }
        // Busy means these may be the previous query's results: none of them
        // is offered until the new ones are in.
        let busy = combobox.listbox.is_some_and(|listbox| {
            [Prop::Busy, Prop::AriaBusy].into_iter().any(|name| {
                listbox
                    .attributes
                    .get_value(name)
                    .is_some_and(|value| value.legacy_bool())
            })
        });
        let offered = || {
            options.iter().find(|option| {
                !busy
                    && option
                        .attributes
                        .get_value(Prop::Autofocus)
                        .is_some_and(|value| value.legacy_bool())
            })
        };
        let next = awaited.or(kept).or_else(|| key(offered().copied()));
        self.point_at_option(next);
    }

    fn point_at_option(&mut self, option: Option<String>) {
        let id = option.as_deref().map(runtime_node_id_for_key);
        self.combobox.active = option;
        if self.active_option_id != id {
            self.active_option_id = id;
            self.invalidate_interaction_restyle();
        }
    }

    /// Whether opening `popover` must leave the focus in the combobox input
    /// that controls it. A press opens it before the input has the focus, so
    /// its `trigger` counts too.
    pub(super) fn combobox_keeps_focus(
        &self,
        tree: &WidgetNode,
        popover: &str,
        trigger: Option<&str>,
    ) -> bool {
        [trigger, self.focused_key.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(|key| resolve(tree, key)?.popup)
            .any(|popup| popup.mesh_key() == Some(popover))
    }

    /// Keys of the focused combobox. `None` leaves the key to the input and
    /// everything behind it.
    pub(super) fn combobox_key(
        &mut self,
        tree: &WidgetNode,
        key: &str,
        modifiers: KeyModifiers,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        if modifiers.ctrl || !matches!(key, "ArrowDown" | "ArrowUp" | "Enter" | "Escape" | "Tab") {
            return Ok(None);
        }
        let Some(focused) = self.focused_key.clone() else {
            return Ok(None);
        };
        let Some(combobox) = resolve(tree, &focused) else {
            return Ok(None);
        };
        // The input method owns these keys while it composes.
        if key != "Tab" && self.input_preedits.contains_key(&combobox.input.id) {
            return Ok(Some(Vec::new()));
        }
        let popup = combobox.popup.and_then(WidgetNode::mesh_key);
        let open = combobox.is_open();
        match key {
            "ArrowDown" | "ArrowUp" => {
                let backward = key == "ArrowUp";
                if modifiers.alt && backward {
                    return self
                        .close_combobox(tree, popup, DisclosureReason::Keyboard)
                        .map(Some);
                }
                if !open {
                    let Some(popup) = popup else {
                        return Ok(None);
                    };
                    if !is_editable_input_key(tree, &focused) {
                        return Ok(Some(Vec::new()));
                    }
                    self.combobox.awaited_edge = (!modifiers.alt).then_some(backward);
                    return self
                        .set_disclosure_open(tree, popup, true, DisclosureReason::Keyboard)
                        .map(Some);
                }
                if modifiers.alt {
                    return Ok(Some(Vec::new()));
                }
                let options = combobox.options();
                if options.is_empty() {
                    self.combobox.awaited_edge = Some(backward);
                    return Ok(Some(Vec::new()));
                }
                let current = options
                    .iter()
                    .position(|option| option.mesh_key() == self.combobox.active.as_deref());
                let last = options.len() - 1;
                // The neighbor of an edge of a windowed list may not be built
                // yet, so there is nowhere to wrap to.
                let windowed = options[0]
                    .attributes
                    .get(Prop::AriaSetsize)
                    .and_then(|size| size.trim().parse::<usize>().ok())
                    .is_some_and(|size| size > options.len());
                let next = match (current, backward) {
                    (Some(index), _) if windowed && index == if backward { 0 } else { last } => {
                        index
                    }
                    (Some(0) | None, true) => last,
                    (Some(index), true) => index - 1,
                    (Some(index), false) if index < last => index + 1,
                    (_, false) => 0,
                };
                let next = options[next].mesh_key().map(str::to_owned);
                self.focus_visible_key = self.focused_key.clone();
                self.focus_visible_id = self.focused_id;
                if let Some(next) = &next {
                    self.reveal_keyboard_focus(tree, next);
                }
                self.point_at_option(next);
                Ok(Some(Vec::new()))
            }
            "Enter" if !modifiers.alt => {
                let Some(active) = self.combobox.active.clone().filter(|active| {
                    combobox
                        .options()
                        .iter()
                        .any(|option| option.mesh_key() == Some(active))
                }) else {
                    return Ok(None);
                };
                let event = self.build_click_event(tree, &active, 0.0, 0.0);
                let mut requests = self.dispatch_activation_handlers(tree, &active, event)?;
                requests.extend(self.close_combobox(tree, popup, DisclosureReason::Select)?);
                Ok(Some(requests))
            }
            "Escape" if !modifiers.alt && open && popup.is_some() => self
                .close_combobox(tree, popup, DisclosureReason::Escape)
                .map(Some),
            _ => Ok(None),
        }
    }

    fn close_combobox(
        &mut self,
        tree: &WidgetNode,
        popup: Option<&str>,
        reason: DisclosureReason,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        self.combobox.awaited_edge = None;
        let Some(popup) = popup.filter(|popup| find_node_by_key(tree, popup).is_some_and(is_open))
        else {
            return Ok(Vec::new());
        };
        self.point_at_option(None);
        self.set_disclosure_open(tree, popup, false, reason)
    }

    /// The text of `input_key` changed: the active option belonged to the old
    /// query, and a closed popup opens for the new one.
    pub(super) fn combobox_edited(
        &mut self,
        tree: &WidgetNode,
        input_key: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(combobox) = resolve(tree, input_key) else {
            return Ok(Vec::new());
        };
        self.combobox.awaited_edge = None;
        self.point_at_option(None);
        match combobox.popup.filter(|popup| !is_open(popup)) {
            Some(popup) => self.set_disclosure_open(
                tree,
                popup.mesh_key().unwrap_or_default(),
                true,
                DisclosureReason::Input,
            ),
            None => Ok(Vec::new()),
        }
    }

    /// Whether a press on `target` belongs to the focused combobox's listbox
    /// and so leaves the focus in its input. `target` may be in the tree of a
    /// popup surface, which the input is not part of.
    pub(super) fn combobox_owns_press(&self, target: &str) -> bool {
        self.combobox.input.is_some()
            && self.combobox.input == self.focused_key
            && self
                .combobox
                .listbox
                .as_deref()
                .is_some_and(|listbox| input::focus_is_within(target, listbox))
    }

    /// The pointer activated `target`: an option closes the popup.
    pub(super) fn combobox_clicked(
        &mut self,
        tree: &WidgetNode,
        target: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if !self.combobox_owns_press(target)
            || !find_node_by_key(tree, target)
                .is_some_and(|node| has_role(node, AccessibilityRole::Option))
        {
            return Ok(Vec::new());
        }
        let popup = self.combobox.popup.clone();
        self.close_combobox(tree, popup.as_deref(), DisclosureReason::Select)
    }

    /// Focus moved, or a press landed outside: close the popup of the combobox
    /// that had the focus before `focused` got it.
    pub(super) fn combobox_left(
        &mut self,
        tree: &WidgetNode,
        reason: DisclosureReason,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if self.combobox.input.is_none() || self.combobox.input == self.focused_key {
            return Ok(Vec::new());
        }
        // Focus that went into the popup itself, such as to a button beside
        // the listbox, keeps it open.
        if let (Some(popup), Some(focused)) = (&self.combobox.popup, &self.focused_key)
            && input::focus_is_within(focused, popup)
        {
            return Ok(Vec::new());
        }
        let popup = self.combobox.popup.take();
        self.combobox = ComboboxState::default();
        self.close_combobox(tree, popup.as_deref(), reason)
    }
}

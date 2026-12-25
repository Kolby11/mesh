//! Core behavior for an editable combobox: a text field with
//! `listbox="<ref>"` and the list box it names
//! ([10 §1.1](../../../../../../../docs/spec/10-keyboard.md#11-editable-combobox)).
//!
//! Keyboard focus never leaves the field. The controller keeps one *active
//! option* per field, identified by the option's `value` so it survives the
//! list being filtered or replaced, shows focus on it, and commits it on
//! Enter, Tab or a click. A list box inside a `<popover open-on="combobox">`
//! anchored to the field is opened and closed through the disclosure
//! controller; any other list box is always shown.

use super::super::disclosure::DisclosureReason;
use super::super::*;
use super::widgets::PressedHandlerSnapshot;
use mesh_core_elements::{NodeEligibility, NodeState, PopoverOpenOn, Prop};

/// How many frames a jump to the first or last option of a windowed list
/// waits for that end of the list to be built.
const EDGE_SETTLE_FRAMES: u8 = 8;

/// Options a Page key moves by when the list box has no measured viewport.
const FALLBACK_PAGE: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    First,
    Last,
}

#[derive(Debug, Clone)]
pub(in crate::component) struct Combobox {
    list_reference: String,
    list_key: Option<String>,
    /// The managed popover that holds the list box, if it has one.
    popover_key: Option<String>,
    must_match: bool,
    autoselect: bool,
    select: Option<PressedHandlerSnapshot>,
    input: Option<PressedHandlerSnapshot>,
    change: Option<PressedHandlerSnapshot>,
    /// `value` of the active option.
    active: Option<String>,
    /// The user moved to the active option; `autoselect` did not pick it.
    chosen: bool,
    /// A frame that shows focus on the active option has been built.
    shown: bool,
    /// The end of a windowed list the active option is travelling to.
    edge: Option<(Edge, u8)>,
    /// Text a `must-match` field returns to when it is left uncommitted.
    committed_text: Option<String>,
}

/// Text fields of one surface that drive a list box, keyed by field key.
#[derive(Debug, Default)]
pub(in crate::component) struct ComboboxRegistry {
    fields: HashMap<String, Combobox>,
    /// The field's own text write is in progress; it must not reopen the
    /// popup the way typing does.
    writing: bool,
}

/// What a combobox did with a key press.
pub(in crate::component) enum ComboboxKey {
    /// Not a combobox key; dispatch it as usual.
    Pass,
    /// Handled here.
    Done(Vec<CoreRequest>),
    /// Handled here, and the usual dispatch still runs (Tab moves on).
    Then(Vec<CoreRequest>),
}

struct ListOption<'a> {
    key: &'a str,
    node: &'a WidgetNode,
    value: String,
    disabled: bool,
}

fn is_option(node: &WidgetNode) -> bool {
    node_is_source(node, &["list-item"])
        || [Prop::Role, Prop::AriaRole].into_iter().any(|name| {
            node.attributes
                .get(name)
                .is_some_and(|role| role.trim().eq_ignore_ascii_case("option"))
        })
}

fn option_value(node: &WidgetNode) -> String {
    node.attributes
        .get(Prop::Value)
        .filter(|value| !value.is_empty())
        .cloned()
        .or_else(|| node.accessibility.label.clone())
        .or_else(|| node.mesh_key().map(str::to_owned))
        .unwrap_or_default()
}

/// The text a committed option leaves in the field.
fn option_label(node: &WidgetNode) -> String {
    node.attributes
        .get(Prop::Label)
        .filter(|label| !label.trim().is_empty())
        .cloned()
        .or_else(|| node.accessibility.label.clone())
        .unwrap_or_else(|| option_value(node))
}

fn collect_options<'a>(node: &'a WidgetNode, parent: NodeEligibility, out: &mut Vec<ListOption<'a>>) {
    for child in &node.children {
        let policy = parent.child(child);
        if !policy.is_visible() {
            continue;
        }
        if is_option(child) {
            if let Some(key) = child.mesh_key() {
                out.push(ListOption {
                    key,
                    node: child,
                    value: option_value(child),
                    disabled: policy.is_disabled() || policy.is_inert(),
                });
            }
        } else {
            collect_options(child, policy, out);
        }
    }
}

/// The options of `list` in document order. Hidden ones are left out;
/// disabled ones are kept so navigation can skip them.
fn list_options(list: &WidgetNode) -> Vec<ListOption<'_>> {
    let mut options = Vec::new();
    collect_options(list, NodeEligibility::ROOT, &mut options);
    options
}

fn is_busy(node: &WidgetNode) -> bool {
    [Prop::Busy, Prop::AriaBusy].into_iter().any(|name| {
        node.attributes
            .get_value(name)
            .is_some_and(|value| value.legacy_bool())
    })
}

fn bool_attribute(node: &WidgetNode, name: Prop) -> bool {
    node.attributes
        .get_value(name)
        .is_some_and(|value| value.legacy_bool())
}

/// Root-to-`key` chain under `node`, inclusive.
fn path_to<'a>(node: &'a WidgetNode, key: &str, path: &mut Vec<&'a WidgetNode>) -> bool {
    path.push(node);
    if node.mesh_key() == Some(key) || node.children.iter().any(|child| path_to(child, key, path)) {
        return true;
    }
    path.pop();
    false
}

/// Whether more options exist past the built ones at `edge` of a windowed
/// list, going by the set position its items author.
fn edge_is_unbuilt(options: &[ListOption<'_>], edge: Edge) -> bool {
    let number = |node: &WidgetNode, name: Prop| {
        node.attributes
            .get(name)
            .and_then(|value| value.trim().parse::<u32>().ok())
    };
    match edge {
        Edge::First => options
            .first()
            .and_then(|option| number(option.node, Prop::AriaPosinset))
            .is_some_and(|position| position > 1),
        Edge::Last => options.last().is_some_and(|option| {
            match (
                number(option.node, Prop::AriaPosinset),
                number(option.node, Prop::AriaSetsize),
            ) {
                (Some(position), Some(size)) => position < size,
                _ => false,
            }
        }),
    }
}

impl ComboboxRegistry {
    pub(in crate::component) fn is_field(&self, key: &str) -> bool {
        self.fields.contains_key(key)
    }

    pub(in crate::component) fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// The field whose list box is on the hovered node chain.
    fn field_for_list(&self, hovered: &[NodeId]) -> Option<&str> {
        self.fields.iter().find_map(|(field, combobox)| {
            let list = runtime_node_id_for_key(combobox.list_key.as_deref()?);
            hovered.contains(&list).then_some(field.as_str())
        })
    }
}

impl FrontendSurfaceComponent {
    /// Re-read the surface's combobox fields from a rebuilt tree. The active
    /// option and the committed text carry over by field key.
    pub(in crate::component) fn refresh_comboboxes(
        &mut self,
        tree: &WidgetNode,
        fields: Vec<&WidgetNode>,
    ) {
        let mut previous = std::mem::take(&mut self.comboboxes.fields);
        for field in fields {
            let (Some(key), Some(reference)) = (
                field.mesh_key(),
                field
                    .attributes
                    .get(Prop::Listbox)
                    .map(|value| value.trim())
                    .filter(|value| !value.is_empty()),
            ) else {
                continue;
            };
            if field.tag != "input" {
                continue;
            }
            let list_key = super::super::disclosure::find_key_by_reference(tree, reference)
                .map(str::to_owned);
            let popover_key = self
                .disclosures
                .popover_for_trigger(key, PopoverOpenOn::Combobox);
            let carried = previous.remove(key).filter(|combobox| {
                combobox.list_reference == reference
            });
            let (active, chosen, shown, edge, committed_text) = carried
                .map(|combobox| {
                    (
                        combobox.active,
                        combobox.chosen,
                        combobox.shown,
                        combobox.edge,
                        combobox.committed_text,
                    )
                })
                .unwrap_or_default();
            self.comboboxes.fields.insert(
                key.to_owned(),
                Combobox {
                    list_reference: reference.to_owned(),
                    list_key,
                    popover_key,
                    must_match: bool_attribute(field, Prop::MustMatch),
                    autoselect: bool_attribute(field, Prop::Autoselect),
                    select: PressedHandlerSnapshot::from_node(field, "select"),
                    input: PressedHandlerSnapshot::from_node(field, "input"),
                    change: PressedHandlerSnapshot::from_node(field, "change"),
                    active,
                    chosen,
                    shown,
                    edge,
                    committed_text,
                },
            );
        }
    }

    fn combobox_is_open(&self, combobox: &Combobox) -> bool {
        combobox
            .popover_key
            .as_deref()
            .is_none_or(|popover| self.disclosures.is_open(popover))
    }

    fn combobox_text(&self, tree: &WidgetNode, field_key: &str) -> String {
        let id = runtime_node_id_for_key(field_key);
        self.input_values
            .get(&id)
            .cloned()
            .or_else(|| {
                find_node_by_key(tree, field_key)
                    .and_then(|node| node.attributes.get(Prop::Value).cloned())
            })
            .unwrap_or_default()
    }

    /// Replace the field's text and tell its `oninput`/`onchange` handlers,
    /// as an edit would, without reopening the popup.
    fn combobox_write_text(
        &mut self,
        field_key: &str,
        text: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let id = runtime_node_id_for_key(field_key);
        if self.input_values.get(&id).map(String::as_str) == Some(text) {
            return Ok(Vec::new());
        }
        self.input_cursors.insert(id, text.len());
        self.input_preedits.remove(&id);
        self.set_input_selection_anchor(id, None);
        self.input_values.insert(id, text.to_owned());
        self.invalidate_text_state();
        let Some(combobox) = self.comboboxes.fields.get(field_key) else {
            return Ok(Vec::new());
        };
        let handlers = [combobox.input.clone(), combobox.change.clone()];
        self.comboboxes.writing = true;
        let mut requests = Vec::new();
        let mut result = Ok(());
        for handler in handlers.into_iter().flatten() {
            match self.call_pressed_handler(&handler, serde_json::json!(text)) {
                Ok(more) => requests.extend(more),
                Err(error) => {
                    result = Err(error);
                    break;
                }
            }
        }
        self.comboboxes.writing = false;
        result.map(|()| requests)
    }

    fn combobox_close(
        &mut self,
        tree: &WidgetNode,
        field_key: &str,
        reason: DisclosureReason,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(popover) = self
            .comboboxes
            .fields
            .get(field_key)
            .and_then(|combobox| combobox.popover_key.clone())
        else {
            return Ok(Vec::new());
        };
        self.set_disclosure_open(tree, &popover, false, reason)
    }

    fn set_combobox_active(&mut self, field_key: &str, active: Option<String>, chosen: bool) {
        let Some(combobox) = self.comboboxes.fields.get_mut(field_key) else {
            return;
        };
        if combobox.active != active {
            combobox.shown = false;
        }
        combobox.chosen = chosen && active.is_some();
        combobox.active = active;
    }

    /// Point the focus highlight at `option_key` now, so the next frame
    /// paints it without waiting for [`Self::reconcile_combobox`].
    fn show_combobox_active(&mut self, tree: &WidgetNode, option_key: Option<&str>, reveal: bool) {
        let id = option_key.map(runtime_node_id_for_key);
        if self.combobox_active_id != id {
            self.combobox_active_id = id;
            self.combobox_active_key = option_key.map(str::to_owned);
            self.invalidate_interaction_restyle();
        }
        if reveal && let Some(key) = option_key {
            self.scroll_focus_into_view(tree, key);
        }
    }

    fn clear_combobox_highlight(&mut self) {
        self.combobox_active_key = None;
        if self.combobox_active_id.take().is_some() {
            self.invalidate_interaction_restyle();
        }
    }

    /// The field's text reached its handlers after an edit: typing opens the
    /// popup. Returns the open proposal's requests.
    pub(in crate::component) fn combobox_text_edited(
        &mut self,
        tree: &WidgetNode,
        field_key: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if self.comboboxes.writing {
            return Ok(Vec::new());
        }
        let Some(combobox) = self.comboboxes.fields.get_mut(field_key) else {
            return Ok(Vec::new());
        };
        // Results for the new text have not arrived: an option `autoselect`
        // picked for the old text is no longer the user's.
        if !combobox.chosen {
            combobox.shown = false;
        }
        let Some(popover) = combobox.popover_key.clone() else {
            return Ok(Vec::new());
        };
        self.set_disclosure_open(tree, &popover, true, DisclosureReason::Input)
    }

    /// Whether the input method is composing in the focused combobox field.
    fn combobox_is_composing(&self, field_key: &str) -> bool {
        self.input_preedits
            .get(&runtime_node_id_for_key(field_key))
            .is_some_and(|preedit| !preedit.text.is_empty())
    }

    pub(in crate::component) fn combobox_key_pressed(
        &mut self,
        tree: &WidgetNode,
        key: &str,
        modifiers: KeyModifiers,
    ) -> Result<ComboboxKey, ComponentError> {
        let Some(field_key) = self
            .focused_key
            .clone()
            .filter(|key| self.comboboxes.is_field(key))
        else {
            return Ok(ComboboxKey::Pass);
        };
        let navigation = matches!(
            key,
            "ArrowDown" | "ArrowUp" | "Home" | "End" | "PageDown" | "PageUp" | "Enter" | "Escape"
        );
        if !navigation && key != "Tab" {
            return Ok(ComboboxKey::Pass);
        }
        // While the input method composes, these keys are its own: they pick
        // and confirm candidates.
        if self.combobox_is_composing(&field_key) {
            return Ok(if navigation {
                ComboboxKey::Done(Vec::new())
            } else {
                ComboboxKey::Pass
            });
        }
        if modifiers.ctrl || (modifiers.shift && key != "Tab") {
            return Ok(ComboboxKey::Pass);
        }
        let combobox = self.comboboxes.fields[&field_key].clone();
        let open = self.combobox_is_open(&combobox);
        if modifiers.alt {
            return match (key, combobox.popover_key.as_deref()) {
                ("ArrowDown", Some(popover)) if !open => self
                    .set_disclosure_open(tree, popover, true, DisclosureReason::Keyboard)
                    .map(ComboboxKey::Done),
                ("ArrowUp", Some(popover)) if open => self
                    .set_disclosure_open(tree, popover, false, DisclosureReason::Keyboard)
                    .map(ComboboxKey::Done),
                ("ArrowDown" | "ArrowUp", _) => Ok(ComboboxKey::Done(Vec::new())),
                _ => Ok(ComboboxKey::Pass),
            };
        }

        let list = combobox
            .list_key
            .as_deref()
            .and_then(|list| find_node_by_key(tree, list));
        let options = list.map(list_options).unwrap_or_default();
        let enabled: Vec<usize> = options
            .iter()
            .enumerate()
            .filter(|(_, option)| !option.disabled)
            .map(|(index, _)| index)
            .collect();
        let active_index = combobox.active.as_deref().and_then(|active| {
            options
                .iter()
                .position(|option| option.value == active && !option.disabled)
        });
        let active_rank = active_index.and_then(|index| enabled.iter().position(|&i| i == index));

        match key {
            "ArrowDown" | "ArrowUp" => {
                let mut requests = Vec::new();
                if !open && let Some(popover) = combobox.popover_key.as_deref() {
                    requests.extend(self.set_disclosure_open(
                        tree,
                        popover,
                        true,
                        DisclosureReason::Keyboard,
                    )?);
                }
                let down = key == "ArrowDown";
                let unbuilt = edge_is_unbuilt(&options, if down { Edge::Last } else { Edge::First });
                let next = match (active_rank, enabled.len()) {
                    (_, 0) => None,
                    // Opening keeps the option that was current; otherwise
                    // Down starts at the first option and Up at the last.
                    (Some(rank), _) if !open => Some(rank),
                    (None, len) => Some(if down { 0 } else { len - 1 }),
                    (Some(rank), len) if down && rank + 1 == len => {
                        // More options follow the built ones: stay and let
                        // the reveal below bring them in rather than wrap.
                        Some(if unbuilt { rank } else { 0 })
                    }
                    (Some(0), len) if !down => Some(if unbuilt { 0 } else { len - 1 }),
                    (Some(rank), _) => Some(if down { rank + 1 } else { rank - 1 }),
                };
                if let Some(rank) = next {
                    let option = &options[enabled[rank]];
                    self.set_combobox_active(&field_key, Some(option.value.clone()), true);
                    self.show_combobox_active(tree, Some(option.key), true);
                } else if !open && let Some(combobox) = self.comboboxes.fields.get_mut(&field_key) {
                    // A closed popup may not have built its options yet.
                    let edge = if down { Edge::First } else { Edge::Last };
                    combobox.edge = Some((edge, EDGE_SETTLE_FRAMES));
                }
                Ok(ComboboxKey::Done(requests))
            }
            "PageDown" | "PageUp" if open && !enabled.is_empty() => {
                let page = self.combobox_page(tree, &options, active_index);
                let rank = match (active_rank, key) {
                    (None, "PageDown") => 0,
                    (None, _) => enabled.len() - 1,
                    (Some(rank), "PageDown") => (rank + page).min(enabled.len() - 1),
                    (Some(rank), _) => rank.saturating_sub(page),
                };
                let option = &options[enabled[rank]];
                self.set_combobox_active(&field_key, Some(option.value.clone()), true);
                self.show_combobox_active(tree, Some(option.key), true);
                Ok(ComboboxKey::Done(Vec::new()))
            }
            // Home and End belong to the caret until the user has moved into
            // the list.
            "Home" | "End" if open && combobox.chosen && active_rank.is_some() => {
                let edge = if key == "Home" { Edge::First } else { Edge::Last };
                let rank = if edge == Edge::First { 0 } else { enabled.len() - 1 };
                let option = &options[enabled[rank]];
                self.set_combobox_active(&field_key, Some(option.value.clone()), true);
                self.show_combobox_active(tree, Some(option.key), true);
                if edge_is_unbuilt(&options, edge) {
                    self.combobox_scroll_to_edge(tree, option.key, edge);
                    if let Some(combobox) = self.comboboxes.fields.get_mut(&field_key) {
                        combobox.edge = Some((edge, EDGE_SETTLE_FRAMES));
                    }
                }
                Ok(ComboboxKey::Done(Vec::new()))
            }
            "Enter" => {
                let committable = open
                    && combobox.shown
                    && (combobox.chosen || !list.is_some_and(is_busy));
                if let Some(index) = active_index.filter(|_| committable) {
                    let (option_key, value, label) = (
                        options[index].key.to_owned(),
                        options[index].value.clone(),
                        option_label(options[index].node),
                    );
                    return self
                        .combobox_commit(tree, &field_key, &option_key, value, label, "enter", true)
                        .map(ComboboxKey::Done);
                }
                if combobox.must_match {
                    return Ok(ComboboxKey::Pass);
                }
                let text = self.combobox_text(tree, &field_key);
                let mut requests = self.combobox_dispatch_select(
                    &field_key,
                    None,
                    &text,
                    &text,
                    "enter",
                )?;
                if let Some(combobox) = self.comboboxes.fields.get_mut(&field_key) {
                    combobox.committed_text = Some(text);
                }
                self.set_combobox_active(&field_key, None, false);
                self.show_combobox_active(tree, None, false);
                requests.extend(self.combobox_close(tree, &field_key, DisclosureReason::Commit)?);
                Ok(ComboboxKey::Done(requests))
            }
            "Escape" => {
                // An open popup closes first, through the disclosure
                // controller; the next Escape reaches the text.
                if open && combobox.popover_key.is_some() {
                    return Ok(ComboboxKey::Pass);
                }
                let text = self.combobox_text(tree, &field_key);
                let target = if combobox.must_match {
                    combobox.committed_text.clone().unwrap_or_default()
                } else {
                    String::new()
                };
                if text == target {
                    return Ok(ComboboxKey::Pass);
                }
                self.set_combobox_active(&field_key, None, false);
                self.show_combobox_active(tree, None, false);
                self.combobox_write_text(&field_key, &target)
                    .map(ComboboxKey::Done)
            }
            "Tab" => {
                let committable = open && combobox.shown && combobox.chosen;
                if let Some(index) = active_index.filter(|_| committable) {
                    let (option_key, value, label) = (
                        options[index].key.to_owned(),
                        options[index].value.clone(),
                        option_label(options[index].node),
                    );
                    return self
                        .combobox_commit(tree, &field_key, &option_key, value, label, "tab", true)
                        .map(ComboboxKey::Then);
                }
                Ok(ComboboxKey::Pass)
            }
            _ => Ok(ComboboxKey::Pass),
        }
    }

    /// Options one Page key moves by: those that fit the list box's scroll
    /// viewport, less one so the last visible option stays in view.
    fn combobox_page(
        &self,
        tree: &WidgetNode,
        options: &[ListOption<'_>],
        active_index: Option<usize>,
    ) -> usize {
        let sample = &options[active_index.unwrap_or(0)];
        let mut path = Vec::new();
        if !path_to(tree, sample.key, &mut path) || sample.node.layout.height <= 0.0 {
            return FALLBACK_PAGE;
        }
        path.iter()
            .rev()
            .find(|node| node.tag == "scroll")
            .map(|scroll| (scroll.layout.height / sample.node.layout.height).floor() as usize)
            .map_or(FALLBACK_PAGE, |fit| fit.saturating_sub(1).max(1))
    }

    /// Jump the list box's scroll viewport to one end, so a windowed list
    /// builds the options there.
    fn combobox_scroll_to_edge(&mut self, tree: &WidgetNode, option_key: &str, edge: Edge) {
        let mut path = Vec::new();
        if !path_to(tree, option_key, &mut path) {
            return;
        }
        let Some(scroll) = path.iter().rev().find(|node| node.tag == "scroll") else {
            return;
        };
        let (_, max_y) = scroll_limits(scroll);
        let current = self.scroll_offsets.get(&scroll.id).copied().unwrap_or_default();
        let mut target = current;
        target.y = match edge {
            Edge::First => 0.0,
            Edge::Last => max_y,
        };
        if self.apply_scroll_target(scroll.id, current, target, &serde_json::json!({})) {
            self.invalidate(ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS);
        }
    }

    fn combobox_dispatch_select(
        &mut self,
        field_key: &str,
        value: Option<&str>,
        label: &str,
        text: &str,
        reason: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(handler) = self
            .comboboxes
            .fields
            .get(field_key)
            .and_then(|combobox| combobox.select.clone())
        else {
            return Ok(Vec::new());
        };
        let mut event = serde_json::json!({
            "type": "select",
            "label": label,
            "text": text,
            "reason": reason,
        });
        // A free-text commit has no option: the key is absent, so scripts
        // read `event.value` as nil.
        if let Some(value) = value {
            event["value"] = serde_json::json!(value);
        }
        self.call_pressed_handler(&handler, event)
    }

    /// Commit an option: run its own activation handlers (unless the pointer
    /// release already did), tell the field's `onselect`, put the option's
    /// label in the field and close the popup.
    #[allow(clippy::too_many_arguments)]
    fn combobox_commit(
        &mut self,
        tree: &WidgetNode,
        field_key: &str,
        option_key: &str,
        value: String,
        label: String,
        reason: &str,
        activate: bool,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let text = self.combobox_text(tree, field_key);
        let mut requests = Vec::new();
        if activate {
            let event = self.build_click_event(tree, option_key, 0.0, 0.0);
            requests.extend(self.dispatch_activation_handlers(tree, option_key, event)?);
        }
        requests.extend(self.combobox_dispatch_select(
            field_key,
            Some(&value),
            &label,
            &text,
            reason,
        )?);
        if let Some(combobox) = self.comboboxes.fields.get_mut(field_key) {
            combobox.committed_text = Some(label.clone());
        }
        self.set_combobox_active(field_key, None, false);
        self.show_combobox_active(tree, None, false);
        requests.extend(self.combobox_write_text(field_key, &label)?);
        requests.extend(self.combobox_close(tree, field_key, DisclosureReason::Commit)?);
        Ok(requests)
    }

    /// The combobox field whose list box holds the hovered node, with that
    /// option when the pointer is over an enabled one.
    fn hovered_combobox_option(
        &self,
        tree: &WidgetNode,
    ) -> Option<(String, Option<(String, String, String)>)> {
        let field = self
            .comboboxes
            .field_for_list(&self.hovered_path)?
            .to_owned();
        let list = self.comboboxes.fields[&field]
            .list_key
            .as_deref()
            .and_then(|list| find_node_by_key(tree, list))?;
        let option = list_options(list)
            .into_iter()
            .find(|option| !option.disabled && self.hovered_path.contains(&option.node.id))
            .map(|option| {
                (
                    option.key.to_owned(),
                    option.value.clone(),
                    option_label(option.node),
                )
            });
        Some((field, option))
    }

    /// Whether a press at the hovered position lands in a combobox's list
    /// box while its field holds focus: the press must not move focus.
    pub(in crate::component) fn combobox_press_keeps_focus(&self) -> bool {
        self.comboboxes
            .field_for_list(&self.hovered_path)
            .is_some_and(|field| self.focused_key.as_deref() == Some(field))
            || self.focused_key.as_deref().is_some_and(|focused| {
                self.comboboxes.fields.get(focused).is_some_and(|combobox| {
                    combobox.popover_key.as_deref().is_some_and(|popover| {
                        self.hovered_path.contains(&runtime_node_id_for_key(popover))
                    })
                })
            })
    }

    /// The pointer moved onto an option: it becomes the active one, as the
    /// arrow keys would make it. Called only for real pointer motion, so a
    /// list scrolling under a resting pointer does not move the highlight.
    pub(in crate::component) fn combobox_pointer_moved(&mut self, tree: &WidgetNode) {
        let Some((field, Some((option_key, value, _)))) = self.hovered_combobox_option(tree) else {
            return;
        };
        if self.focused_key.as_deref() != Some(field.as_str())
            || self.comboboxes.fields[&field].active.as_deref() == Some(value.as_str())
        {
            return;
        }
        self.set_combobox_active(&field, Some(value), true);
        self.show_combobox_active(tree, Some(&option_key), false);
    }

    /// A primary click completed on `option_key`; its own handlers have run.
    pub(in crate::component) fn combobox_option_clicked(
        &mut self,
        tree: &WidgetNode,
        option_key: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some((field, Some((hovered_key, value, label)))) = self.hovered_combobox_option(tree)
        else {
            return Ok(Vec::new());
        };
        if !self.hovered_path.contains(&runtime_node_id_for_key(option_key)) {
            return Ok(Vec::new());
        }
        self.combobox_commit(tree, &field, &hovered_key, value, label, "click", false)
    }

    /// The popup of `popover_key` closed for `reason` without a commit: a
    /// `must-match` field left by the pointer or by focus drops its
    /// uncommitted text. Escape only closes; the next Escape reverts.
    pub(in crate::component) fn combobox_popup_closed(
        &mut self,
        popover_key: &str,
        reason: DisclosureReason,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(field) = self
            .comboboxes
            .fields
            .iter()
            .find(|(_, combobox)| combobox.popover_key.as_deref() == Some(popover_key))
            .map(|(field, _)| field.clone())
        else {
            return Ok(Vec::new());
        };
        self.set_combobox_active(&field, None, false);
        self.clear_combobox_highlight();
        if matches!(
            reason,
            DisclosureReason::Outside | DisclosureReason::Focus | DisclosureReason::Dismiss
        ) {
            return self.combobox_revert(&field);
        }
        Ok(Vec::new())
    }

    fn combobox_revert(&mut self, field_key: &str) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(combobox) = self.comboboxes.fields.get(field_key) else {
            return Ok(Vec::new());
        };
        if !combobox.must_match {
            return Ok(Vec::new());
        }
        let target = combobox.committed_text.clone().unwrap_or_default();
        self.combobox_write_text(field_key, &target)
    }

    /// Focus left `field_key`: its popup closes and a `must-match` field
    /// drops uncommitted text.
    pub(in crate::component) fn combobox_blurred(
        &mut self,
        tree: &WidgetNode,
        field_key: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if !self.comboboxes.is_field(field_key) {
            return Ok(Vec::new());
        }
        self.set_combobox_active(field_key, None, false);
        self.clear_combobox_highlight();
        let mut requests = self.combobox_close(tree, field_key, DisclosureReason::Focus)?;
        requests.extend(self.combobox_revert(field_key)?);
        Ok(requests)
    }

    /// Bring the active option in line with the frame's tree: it follows its
    /// `value` through a filtered or replaced list, is dropped when that
    /// option is gone or disabled, and `autoselect` then picks the first
    /// enabled option unless the list box is busy.
    pub(in crate::component) fn reconcile_combobox(&mut self, tree: &WidgetNode) {
        let field_key = self
            .focused_key
            .clone()
            .filter(|key| self.comboboxes.is_field(key));
        let Some(field_key) = field_key else {
            self.clear_combobox_highlight();
            return;
        };
        let combobox = self.comboboxes.fields[&field_key].clone();
        let list = combobox
            .list_key
            .as_deref()
            .and_then(|list| find_node_by_key(tree, list));
        let options = list.map(list_options).unwrap_or_default();
        let open = self.combobox_is_open(&combobox);
        let busy = list.is_some_and(is_busy);

        let mut active = combobox.active.clone().filter(|_| open);
        let mut chosen = combobox.chosen;
        let mut edge = combobox.edge;
        let mut reveal = false;
        if let Some((target, frames)) = edge {
            let at_edge = match target {
                Edge::First => options.iter().find(|option| !option.disabled),
                Edge::Last => options.iter().rev().find(|option| !option.disabled),
            };
            if let Some(option) = at_edge.filter(|_| open) {
                active = Some(option.value.clone());
                chosen = true;
                reveal = true;
            }
            let settled = !options.is_empty() && !edge_is_unbuilt(&options, target);
            edge = (open && !settled && frames > 1).then_some((target, frames - 1));
        }
        let find = |value: &str| {
            options
                .iter()
                .find(|option| option.value == value && !option.disabled)
        };
        if active.as_deref().is_some_and(|value| find(value).is_none()) {
            active = None;
            chosen = false;
        }
        if active.is_none() && open && combobox.autoselect && !busy {
            active = options
                .iter()
                .find(|option| !option.disabled)
                .map(|option| option.value.clone());
            chosen = false;
        }
        let node = active.as_deref().and_then(find);
        let id = node.map(|option| option.node.id);
        let shown = combobox.active == active
            && self.combobox_active_id == id
            && node.is_some_and(|option| {
                option.node.state.contains(NodeState::FOCUS_VISIBLE)
            });
        let option_key = node.map(|option| option.key.to_owned());
        // The text a field holds when it is first engaged is what
        // `must-match` returns to until something is committed.
        let initial_text = combobox
            .committed_text
            .is_none()
            .then(|| self.combobox_text(tree, &field_key));
        if let Some(entry) = self.comboboxes.fields.get_mut(&field_key) {
            if entry.committed_text.is_none() {
                entry.committed_text = initial_text;
            }
            entry.shown = (entry.shown && entry.active == active) || shown;
            entry.active = active;
            entry.chosen = chosen;
            entry.edge = edge;
        }
        self.show_combobox_active(tree, option_key.as_deref(), reveal);
    }
}

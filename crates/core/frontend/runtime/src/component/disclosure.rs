//! Core disclosure behavior for `<popover open-on="hover|click">`
//! ([elements guide](../../../../../../docs/frontend/elements.md#popover-disclosure)).
//!
//! A trigger and its popover usually live in different components of one
//! surface, so the open/close policy cannot belong to either script without a
//! bridge of forwarded events. The controller observes the surface's shared
//! hover path, pointer capture, focus, and keys instead, and proposes every
//! change to the popover's owner: it writes a simple `open={variable}`
//! binding and dispatches `openchange` with `{ open, reason }`. Scripts keep
//! authority over `open`; the controller never holds a second copy of it.

use super::*;
use mesh_core_elements::Prop;
use mesh_core_elements::{HOVER_INTENT_CLOSE_DELAY, PopoverOpenOn};

/// Why the controller proposed an open-state change. Passed to `openchange`
/// handlers as `event.reason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DisclosureReason {
    /// The pointer entered the trigger.
    Hover,
    /// Hover intent expired after the pointer left trigger and popup.
    Leave,
    /// A press on the trigger of a click-opened popover.
    Trigger,
    /// Keyboard activation of the trigger.
    Keyboard,
    Escape,
    /// A press outside both trigger and popup.
    Outside,
    /// Keyboard focus moved outside both trigger and popup.
    Focus,
    /// The compositor dismissed the popup surface.
    Dismiss,
    /// The text of a combobox field changed.
    Input,
    /// A combobox committed an option or its text.
    Commit,
}

impl DisclosureReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Hover => "hover",
            Self::Leave => "leave",
            Self::Trigger => "trigger",
            Self::Keyboard => "keyboard",
            Self::Escape => "escape",
            Self::Outside => "outside",
            Self::Focus => "focus",
            Self::Dismiss => "dismiss",
            Self::Input => "input",
            Self::Commit => "commit",
        }
    }
}

#[derive(Debug, Clone)]
struct Disclosure {
    trigger_key: String,
    open_on: PopoverOpenOn,
    open: bool,
    parent_menu: Option<String>,
    leave_origin: Option<(f32, f32)>,
    open_at: Option<Instant>,
    /// Pointer over the trigger or the popup at the last hover transition.
    pointer_inside: bool,
    close_at: Option<Instant>,
}

/// A ray from the point where the pointer left the row to either near corner
/// of the submenu bounds encloses the region where crossing a sibling is incidental.
fn heads_into_submenu(
    origin: (f32, f32),
    previous: (f32, f32),
    current: (f32, f32),
    (left, top, right, bottom): (f32, f32, f32, f32),
) -> bool {
    let edge = if origin.0 < left {
        left
    } else if origin.0 > right {
        right
    } else {
        return false;
    };
    let t = (current.0 - origin.0) / (edge - origin.0);
    (0.0..=1.0).contains(&t)
        && (edge - current.0).abs() < (edge - previous.0).abs()
        && current.1 >= origin.1 + (top - origin.1) * t
        && current.1 <= origin.1 + (bottom - origin.1) * t
}

/// Popovers of one surface that resolve a trigger, keyed by popover node key.
/// Manual popovers are tracked too: their triggers' tooltips are suppressed
/// while they are open.
#[derive(Debug, Default)]
pub(super) struct DisclosureRegistry {
    pub(super) bindings_changed: bool,
    entries: HashMap<String, Disclosure>,
    /// Popover whose subtree took the current pointer press. A drag that starts
    /// inside the popup (a slider) holds it open until release.
    captured: Option<String>,
    /// Trigger activation keys already handled on press, so their release
    /// does not toggle again.
    key_presses: HashSet<(String, String)>,
}

impl DisclosureRegistry {
    /// Class and style patches leave trigger resolution intact. Any popover
    /// or menu patch can change its open state or activation policy.
    pub(super) fn observe_patch(&mut self, before: &WidgetNode, after: &WidgetNode) {
        self.bindings_changed |= matches!(source_element_tag(after), "popover" | "menu")
            || source_element_tag(before) != source_element_tag(after)
            || before.mesh_key() != after.mesh_key()
            || before.bind_this() != after.bind_this()
            || light_dismiss::is_light_dismissible(before)
                != light_dismiss::is_light_dismissible(after)
            || [Prop::Ref, Prop::Id, Prop::Role]
                .iter()
                .any(|&name| before.attributes.get(name) != after.attributes.get(name));
    }

    pub(super) fn pending_menu_open(&self) -> bool {
        self.entries.values().any(|entry| entry.open_at.is_some())
    }

    pub(super) fn cancel_pointer_menu_intent(&mut self, tree: &WidgetNode, focus: Option<&str>) {
        for (key, entry) in &mut self.entries {
            entry.open_at = None;
            if entry.parent_menu.is_some()
                && entry.close_at.is_some()
                && focus.is_some_and(|focus| {
                    focus == entry.trigger_key
                        || find_node_by_key(tree, key)
                            .is_some_and(|menu| subtree_contains_key(menu, focus))
                })
            {
                entry.close_at = None;
                entry.leave_origin = None;
            }
        }
    }

    fn managed(&self) -> impl Iterator<Item = (&String, &Disclosure)> {
        self.entries
            .iter()
            .filter(|(_, disclosure)| disclosure.open_on.is_managed())
    }

    pub(super) fn open_popup_for<'a>(
        &self,
        tree: &'a WidgetNode,
        current: &str,
    ) -> Option<&'a WidgetNode> {
        self
            .managed()
            .filter(|(_, entry)| entry.open)
            .filter_map(|(key, _)| find_node_by_key(tree, key))
            .filter(|node| {
                source_element_tag(node) == "popover" && subtree_contains_key(node, current)
            })
            .reduce(|a, b| {
                if b.mesh_key().is_some_and(|key| subtree_contains_key(a, key)) {
                    b
                } else {
                    a
                }
            })
    }

    pub(super) fn adjacent_tab_stop(
        &self,
        tree: &WidgetNode,
        current: &str,
        backward: bool,
    ) -> Option<String> {
        let popup = self.open_popup_for(tree, current)?;
        let stops = mesh_core_interaction::collect_focus_traversal_from(popup, Some(current));
        let index = stops.iter().position(|key| key == current)?;
        let next = if backward {
            index.checked_sub(1)?
        } else {
            index + 1
        };
        stops.get(next).cloned()
    }

    pub(super) fn has_entries(&self) -> bool {
        !self.entries.is_empty()
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.entries
            .values()
            .flat_map(|disclosure| {
                [disclosure.close_at, disclosure.open_at]
                    .into_iter()
                    .flatten()
            })
            .min()
    }

    /// Whether `owner_key`'s tooltip is hidden because the popover it triggers
    /// is open and would cover or duplicate it.
    pub(super) fn suppresses_tooltip(&self, owner_key: &str) -> bool {
        self.entries
            .values()
            .any(|disclosure| disclosure.open && disclosure.trigger_key == owner_key)
    }

    pub(super) fn record_key_press(&mut self, trigger_key: &str, key: &str) {
        self.key_presses
            .insert((trigger_key.to_owned(), key.to_owned()));
    }

    pub(super) fn take_key_press(&mut self, trigger_key: &str, key: &str) -> bool {
        self.key_presses
            .remove(&(trigger_key.to_owned(), key.to_owned()))
    }

    /// A combobox field is not a button: its keys belong to
    /// [`super::input::ComboboxKey`] handling, so it is never returned here.
    fn trigger_disclosure(&self, trigger_key: &str) -> Option<(&String, &Disclosure)> {
        self.managed().find(|(_, disclosure)| {
            disclosure.trigger_key == trigger_key && disclosure.open_on != PopoverOpenOn::Combobox
        })
    }

    pub(super) fn popover_for_trigger(
        &self,
        trigger_key: &str,
        open_on: PopoverOpenOn,
    ) -> Option<String> {
        self.entries
            .iter()
            .find(|(_, disclosure)| {
                disclosure.trigger_key == trigger_key && disclosure.open_on == open_on
            })
            .map(|(key, _)| key.clone())
    }

    pub(super) fn is_open(&self, popover_key: &str) -> bool {
        self.entries
            .get(popover_key)
            .is_some_and(|disclosure| disclosure.open)
    }
}

impl FrontendSurfaceComponent {
    /// Whether `node` is a promoted popover wrapper whose popover is closed
    /// and not playing an entrance or exit. Such a subtree is neither painted
    /// in the parent nor mapped as a child surface, so per-frame passes skip
    /// it; it is built, restyled and laid out like any other subtree.
    pub(super) fn is_dormant_popover_wrapper(&self, node: &WidgetNode) -> bool {
        node.is_promoted_popover()
            && node.children.first().is_some_and(|popover| {
                source_element_tag(popover) == "popover"
                    && !popover.is_popover_open()
                    && popover.mesh_key().is_none_or(|key| {
                        !self.closing_child_keys.contains(key)
                            && !self.entering_child_keys.contains(key)
                    })
            })
    }
}

/// Whether `node` is the element an `anchor-ref` names: its key, `ref`, `id`,
/// or `bind:this` binding.
pub(super) fn node_matches_reference(node: &WidgetNode, reference: &str) -> bool {
    node.mesh_key().is_some_and(|key| key == reference)
        || node.bind_this() == Some(reference)
        || [Prop::Ref, Prop::Id].into_iter().any(|name| {
            node.attributes
                .get(name)
                .is_some_and(|value| value == reference)
        })
}

pub(super) fn find_key_by_reference<'a>(node: &'a WidgetNode, reference: &str) -> Option<&'a str> {
    if node_matches_reference(node, reference) {
        return node.mesh_key();
    }
    node.children
        .iter()
        .find_map(|child| find_key_by_reference(child, reference))
}

fn subtree_contains_key(node: &WidgetNode, key: &str) -> bool {
    node.mesh_key() == Some(key)
        || node
            .children
            .iter()
            .any(|child| subtree_contains_key(child, key))
}

fn collect_popovers<'a>(
    node: &'a WidgetNode,
    out: &mut Vec<&'a WidgetNode>,
    comboboxes: &mut Vec<&'a WidgetNode>,
    light_dismissible: &mut Vec<&'a WidgetNode>,
) {
    mesh_core_elements::frame_work::visit(mesh_core_elements::frame_work::Pass::DisclosureRefresh);
    if node.attributes.contains_key(Prop::Listbox) {
        comboboxes.push(node);
    }
    let hover_menu = source_element_tag(node) == "menu"
        && node
            .attributes
            .get(Prop::OpenOn)
            .is_some_and(|mode| mode == "hover")
        && node.open_binding().is_some();
    if (source_element_tag(node) == "popover" || hover_menu) && node.mesh_key().is_some() {
        out.push(node);
    }
    if light_dismiss::is_light_dismissible(node) {
        light_dismissible.push(node);
    }
    for child in &node.children {
        collect_popovers(child, out, comboboxes, light_dismissible);
    }
}

impl FrontendSurfaceComponent {
    /// Re-read popovers, their triggers, their open state, and light-dismiss
    /// elements from a freshly built or patched tree. Pointer and deadline
    /// state carries over.
    pub(super) fn refresh_disclosures(&mut self, tree: &WidgetNode) {
        let mut popovers = Vec::new();
        let mut comboboxes = Vec::new();
        let mut light_dismissible = Vec::new();
        collect_popovers(tree, &mut popovers, &mut comboboxes, &mut light_dismissible);
        self.light_dismissals.refresh(&light_dismissible, &popovers);
        let mut previous = std::mem::take(&mut self.disclosures.entries);
        let mut newly_open_triggers = Vec::new();
        for popover in popovers {
            let (parent_menu, trigger_key) = if source_element_tag(popover) == "menu" {
                let Some((parent, trigger)) =
                    mesh_core_interaction::parent_menu_trigger(tree, popover)
                else {
                    continue;
                };
                (parent.mesh_key().map(str::to_owned), trigger)
            } else {
                let Some(trigger) = popover
                    .popover_anchor_reference()
                    .and_then(|reference| find_key_by_reference(tree, reference))
                else {
                    continue;
                };
                (None, trigger.to_owned())
            };
            let key = popover.mesh_key().expect("collected popovers have keys");
            let open = popover.is_popover_open();
            let open_on = PopoverOpenOn::from_node(popover).unwrap_or_default();
            let carried = previous.remove(key).filter(|entry| {
                entry.trigger_key == trigger_key
                    && entry.parent_menu == parent_menu
                    && entry.open_on == open_on
            });
            if open && !carried.as_ref().is_some_and(|disclosure| disclosure.open) {
                newly_open_triggers.push(trigger_key.to_string());
            }
            let (pointer_inside, close_at, open_at, leave_origin) = carried
                .map(|disclosure| {
                    (
                        disclosure.pointer_inside,
                        disclosure.close_at,
                        disclosure.open_at,
                        disclosure.leave_origin,
                    )
                })
                .unwrap_or_default();
            self.disclosures.entries.insert(
                key.to_string(),
                Disclosure {
                    trigger_key: trigger_key.to_string(),
                    open_on,
                    open,
                    parent_menu,
                    leave_origin,
                    open_at: open_at.filter(|_| !open),
                    pointer_inside,
                    close_at: close_at.filter(|_| open),
                },
            );
        }
        if self
            .disclosures
            .captured
            .as_ref()
            .is_some_and(|key| !self.disclosures.entries.contains_key(key))
        {
            self.disclosures.captured = None;
        }
        self.sync_expanded_triggers();
        for trigger_key in newly_open_triggers {
            self.hide_trigger_tooltip(&trigger_key);
        }
        self.refresh_comboboxes(tree, comboboxes);
    }

    fn hide_trigger_tooltip(&mut self, trigger_key: &str) {
        if self
            .hovered_tooltip
            .as_ref()
            .is_some_and(|(owner, _)| owner == trigger_key)
        {
            self.dismiss_hovered_tooltip();
        }
    }

    /// Hide the hovered element's tooltip, shown or pending, until the pointer
    /// moves to another tooltip owner.
    pub(super) fn dismiss_hovered_tooltip(&mut self) {
        if self.hovered_tooltip.is_some() || self.tooltip_visible || self.hover_start.is_some() {
            self.hovered_tooltip = None;
            self.hover_start = None;
            self.tooltip_visible = false;
            self.tooltip_appeared_at = None;
            self.tooltip_target_cache.clear();
            self.invalidate_hover_change(true);
        }
    }

    fn sync_expanded_triggers(&mut self) {
        let expanded = self
            .disclosures
            .entries
            .values()
            .filter(|disclosure| disclosure.open)
            .map(|disclosure| runtime_node_id_for_key(&disclosure.trigger_key))
            .collect::<HashSet<_>>();
        if expanded != self.expanded_triggers {
            self.expanded_triggers = expanded;
            self.invalidate_interaction_restyle();
        }
    }

    /// Apply hover intent after the surface hover path changed: entering a
    /// hover trigger opens its popover; leaving trigger and popup schedules a
    /// close that re-entering either cancels.
    pub(super) fn update_disclosure_hover(
        &mut self,
        tree: &WidgetNode,
        previous_path: &[String],
        previous_pos: (f32, f32),
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let now = mesh_core_scripting::clock::now();
        let mut opens = Vec::new();
        for (key, disclosure) in &mut self.disclosures.entries {
            if disclosure.open_on != PopoverOpenOn::Hover {
                continue;
            }
            let on_trigger = self
                .hovered_event_path
                .iter()
                .any(|entry| *entry == disclosure.trigger_key);
            let inside = on_trigger
                || self.hovered_event_path.iter().any(|entry| entry == key)
                || self.disclosures.captured.as_deref() == Some(key.as_str());
            let entered_trigger = on_trigger
                && !previous_path
                    .iter()
                    .any(|entry| *entry == disclosure.trigger_key);
            disclosure.pointer_inside = inside;
            if !on_trigger {
                disclosure.open_at = None;
            }
            if inside {
                disclosure.leave_origin = None;
                disclosure.close_at = None;
            } else if disclosure.open && disclosure.close_at.is_none() {
                disclosure.close_at = Some(now + HOVER_INTENT_CLOSE_DELAY);
                disclosure.leave_origin = Some(previous_pos);
            }
            if on_trigger && (entered_trigger || disclosure.open_at.is_some()) && !disclosure.open {
                opens.push(key.clone());
            }
        }
        let mut requests = Vec::new();
        for key in opens {
            if let Some(parent) = self.disclosures.entries[&key].parent_menu.as_deref() {
                let siblings: Vec<_> = self
                    .disclosures
                    .entries
                    .iter()
                    .filter(|(other, d)| {
                        *other != &key && d.open && d.parent_menu.as_deref() == Some(parent)
                    })
                    .map(|(key, d)| (key.clone(), d.leave_origin, d.close_at))
                    .collect();
                let delay = siblings.iter().find_map(|(other, origin, deadline)| {
                    let bounds = find_node_bounds_by_key(tree, other, 0.0, 0.0)?;
                    heads_into_submenu((*origin)?, previous_pos, self.hovered_pos, bounds)
                        .then_some((*deadline)?)
                });
                if let Some(deadline) = delay {
                    self.disclosures.entries.get_mut(&key).unwrap().open_at = Some(deadline);
                    continue;
                }
                for (other, _, _) in siblings {
                    requests.extend(self.set_disclosure_open(
                        tree,
                        &other,
                        false,
                        DisclosureReason::Leave,
                    )?);
                }
            }
            requests.extend(self.set_disclosure_open(tree, &key, true, DisclosureReason::Hover)?);
        }
        Ok(requests)
    }

    /// Handle a primary press at the current hover path: toggle a click
    /// trigger, capture a press inside a popup, and close every open managed
    /// popover the press landed outside of.
    pub(super) fn disclosure_pointer_pressed(
        &mut self,
        tree: &WidgetNode,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let mut changes = Vec::new();
        let mut captured = None;
        for (key, disclosure) in self.disclosures.managed() {
            let on_trigger = self
                .hovered_event_path
                .iter()
                .any(|entry| *entry == disclosure.trigger_key);
            let in_popup = self.hovered_event_path.iter().any(|entry| entry == key);
            if in_popup {
                captured = Some(key.clone());
            } else if on_trigger {
                // Pressing in an open field places the caret, no more.
                if disclosure.open_on == PopoverOpenOn::Click
                    && !(disclosure.open && is_input_key(tree, &disclosure.trigger_key))
                {
                    changes.push((key.clone(), !disclosure.open, DisclosureReason::Trigger));
                }
            } else if disclosure.open {
                changes.push((key.clone(), false, DisclosureReason::Outside));
            }
        }
        self.disclosures.captured = captured;
        let mut requests = Vec::new();
        for (key, open, reason) in changes {
            requests.extend(self.set_disclosure_open(tree, &key, open, reason)?);
        }
        Ok(requests)
    }

    /// Close every open managed popover for a press on another component's
    /// surface, which lies outside all of them.
    pub(in crate::component) fn disclosure_pressed_elsewhere(
        &mut self,
        tree: &WidgetNode,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        self.disclosures.captured = None;
        let open = self
            .disclosures
            .managed()
            .filter(|(_, disclosure)| disclosure.open)
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        let mut requests = Vec::new();
        for key in open {
            requests.extend(self.set_disclosure_open(
                tree,
                &key,
                false,
                DisclosureReason::Outside,
            )?);
        }
        Ok(requests)
    }

    /// Release a press captured by a popup; hover intent resumes from the
    /// pointer's current position.
    pub(super) fn disclosure_pointer_released(&mut self) {
        let Some(key) = self.disclosures.captured.take() else {
            return;
        };
        let pointer_inside = self.hovered_event_path.iter().any(|entry| *entry == key);
        if let Some(disclosure) = self.disclosures.entries.get_mut(&key) {
            let on_trigger = self
                .hovered_event_path
                .iter()
                .any(|entry| *entry == disclosure.trigger_key);
            disclosure.pointer_inside = pointer_inside || on_trigger;
            if disclosure.open_on == PopoverOpenOn::Hover
                && disclosure.open
                && !disclosure.pointer_inside
            {
                disclosure.close_at = Some(mesh_core_scripting::clock::now() + HOVER_INTENT_CLOSE_DELAY);
            }
        }
    }

    /// Keyboard activation of a managed trigger. A trigger with its own
    /// `onclick` keeps Enter/Space for that action; it opens with ArrowDown.
    /// Returns `None` when `node_key` is not a trigger this key operates.
    pub(super) fn disclosure_trigger_key(
        &mut self,
        tree: &WidgetNode,
        node_key: &str,
        key: &str,
        activation: bool,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        let Some((popover_key, open)) = self
            .disclosures
            .trigger_disclosure(node_key)
            .map(|(popover_key, disclosure)| (popover_key.clone(), disclosure.open))
        else {
            return Ok(None);
        };
        let next = if key == "ArrowDown" {
            if open {
                return Ok(None);
            }
            true
        } else if activation {
            let has_click = find_node_by_key(tree, node_key).is_some_and(|node| {
                node.event_handlers.contains_key("click")
                    || node.event_handler_calls.contains_key("click")
            });
            if has_click {
                return Ok(None);
            }
            !open
        } else {
            return Ok(None);
        };
        self.set_disclosure_open(tree, &popover_key, next, DisclosureReason::Keyboard)
            .map(Some)
    }

    /// Open or close the popover of a managed trigger, whatever the trigger's
    /// own `onclick` does. Returns `None` when `node_key` is no such trigger.
    pub(super) fn expand_popover(
        &mut self,
        tree: &WidgetNode,
        node_key: &str,
        open: bool,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        let Some(popover_key) = self
            .disclosures
            .trigger_disclosure(node_key)
            .map(|(popover_key, _)| popover_key.clone())
        else {
            return Ok(None);
        };
        self.set_disclosure_open(tree, &popover_key, open, DisclosureReason::Keyboard)
            .map(Some)
    }

    /// Escape with focus on a managed trigger or inside its popup closes the
    /// popover and returns focus to the trigger.
    pub(super) fn disclosure_escape(
        &mut self,
        tree: &WidgetNode,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        let Some(focused) = self.focused_key.clone() else {
            return Ok(None);
        };
        let open_around_focus = |(key, disclosure): (&String, &Disclosure)| {
            let within = disclosure.open
                && (disclosure.trigger_key == focused
                    || find_node_by_key(tree, key)
                        .is_some_and(|popover| subtree_contains_key(popover, &focused)));
            within.then(|| (key.clone(), disclosure.trigger_key.clone()))
        };
        // Popovers nest: only the innermost one closes.
        let target = self
            .disclosures
            .managed()
            .filter_map(open_around_focus)
            .reduce(|outer, candidate| {
                let nested = find_node_by_key(tree, &outer.0)
                    .is_some_and(|popover| subtree_contains_key(popover, &candidate.0));
                if nested { candidate } else { outer }
            });
        let Some((popover_key, trigger_key)) = target else {
            return Ok(None);
        };
        if focused != trigger_key {
            self.embedded_popover_return_focus = Some(trigger_key);
            self.pending_embedded_popover_focus_restore = Some(self.focus_visible_key.is_some());
        }
        self.set_disclosure_open(tree, &popover_key, false, DisclosureReason::Escape)
            .map(Some)
    }

    /// After keyboard focus moved, close open managed popovers whose trigger
    /// and popup both lost it, unless the pointer still holds them open.
    pub(super) fn disclosure_focus_moved(
        &mut self,
        tree: &WidgetNode,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(focused) = self.focused_key.clone() else {
            return Ok(Vec::new());
        };
        let closes = self
            .disclosures
            .managed()
            .filter(|(key, disclosure)| {
                disclosure.open
                    && !disclosure.pointer_inside
                    && disclosure.trigger_key != focused
                    && find_node_by_key(tree, key)
                        .is_some_and(|popover| !subtree_contains_key(popover, &focused))
            })
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        let mut requests = Vec::new();
        for key in closes {
            requests.extend(self.set_disclosure_open(
                tree,
                &key,
                false,
                DisclosureReason::Focus,
            )?);
        }
        Ok(requests)
    }

    /// The compositor dismissed the child surface showing `node_key` (a
    /// popover or its promoted wrapper); propose closing its popover so the next trigger
    /// press opens it again instead of toggling a popup that is already gone.
    pub(in crate::component) fn disclosure_child_dismissed(
        &mut self,
        tree: &WidgetNode,
        node_key: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(popover_key) = find_node_by_key(tree, node_key)
            .and_then(|node| {
                if source_element_tag(node) == "popover" {
                    Some(node)
                } else {
                    node.children.first()
                }
            })
            .filter(|popover| source_element_tag(popover) == "popover" && popover.is_popover_open())
            .and_then(WidgetNode::mesh_key)
            .map(str::to_owned)
        else {
            return Ok(Vec::new());
        };
        self.set_disclosure_open(tree, &popover_key, false, DisclosureReason::Dismiss)
    }

    /// Close popovers whose hover intent expired.
    pub(super) fn run_due_disclosures(
        &mut self,
        tree: &WidgetNode,
        now: Instant,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let due = self
            .disclosures
            .entries
            .iter_mut()
            .filter_map(|(key, disclosure)| {
                let expired = disclosure.close_at.is_some_and(|deadline| deadline <= now);
                expired.then(|| {
                    disclosure.close_at = None;
                    key.clone()
                })
            })
            .collect::<Vec<_>>();
        let mut requests = Vec::new();
        for key in due {
            requests.extend(self.set_disclosure_open(
                tree,
                &key,
                false,
                DisclosureReason::Leave,
            )?);
        }
        let opens: Vec<_> = self
            .disclosures
            .entries
            .iter()
            .filter(|(_, entry)| {
                entry.open_at.is_some_and(|time| time <= now) && entry.pointer_inside
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in opens {
            requests.extend(self.set_disclosure_open(tree, &key, true, DisclosureReason::Hover)?);
        }
        Ok(requests)
    }

    /// Propose an open-state change to the popover's owner: write its simple
    /// `open` binding, then dispatch `openchange`.
    pub(super) fn set_disclosure_open(
        &mut self,
        tree: &WidgetNode,
        popover_key: &str,
        open: bool,
        reason: DisclosureReason,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(popover) = find_node_by_key(tree, popover_key) else {
            return Ok(Vec::new());
        };
        let mut combobox = false;
        if let Some(disclosure) = self.disclosures.entries.get_mut(popover_key) {
            disclosure.close_at = None;
            disclosure.open_at = None;
            if disclosure.open == open {
                return Ok(Vec::new());
            }
            disclosure.open = open;
            combobox = disclosure.open_on == PopoverOpenOn::Combobox;
            if open {
                let trigger_key = disclosure.trigger_key.clone();
                self.hide_trigger_tooltip(&trigger_key);
            }
        }
        // A popover the user opens takes focus however they opened it; one
        // that hover reveals leaves focus where it is, and a combobox popup
        // never takes it from the field.
        if open && !combobox {
            let visible = match reason {
                DisclosureReason::Trigger => Some(false),
                DisclosureReason::Keyboard => Some(true),
                _ => None,
            };
            if let Some(visible) = visible {
                self.pending_embedded_popover_focus = Some(super::PendingPopoverFocus {
                    visible,
                    popover_key: Some(popover_key.to_owned()),
                });
            }
        }
        self.sync_expanded_triggers();
        let mut requests = Vec::new();
        if let Some(binding) = popover.open_binding() {
            let variable = binding.variable.as_ref();
            let owner = binding.owner.as_deref();
            requests.extend(self.run_script_call(owner, "openchange", |script_ctx| {
                script_ctx
                    .assign_global(variable, &serde_json::json!(open))
                    .map(|()| Vec::new())
            })?);
        }
        let event = serde_json::json!({
            "type": "openchange",
            "open": open,
            "reason": reason.as_str(),
        });
        requests.extend(self.call_resolved_node_handler(popover, "openchange", &[event])?);
        if combobox && !open {
            requests.extend(self.combobox_popup_closed(popover_key, reason)?);
        }
        Ok(requests)
    }
}

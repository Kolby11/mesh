use super::*;
use mesh_core_elements::Prop;
use mesh_core_interaction::{
    ElementBehaviorAction, ElementBehaviorState, KeyInput, KeyPhase, MenuAction, MenuState,
    active_modal_scope, dispatch_element_key, initial_focus_target, menu_for_key, menu_items,
    menu_label, nested_menu, open_focus_scopes, parent_menu_trigger, scope_contains,
};

#[derive(Debug, Default)]
pub(super) struct PrimitiveState {
    scopes: Vec<(String, Option<String>)>,
    pending_menu_focus: Option<String>,
    typeahead: String,
    typeahead_menu: Option<String>,
    pub(super) typed_at: Option<Instant>,
    blocked_pointer: bool,
    consumed_keys: HashSet<String>,
    /// The focused element each held key was pressed on.
    pressed_on: HashMap<String, Option<String>>,
    /// Focusable `autofocus` elements already seen in the retained tree.
    seen_autofocus_keys: HashSet<String>,
}

impl FrontendSurfaceComponent {
    pub(super) fn primitives_need_focus_refresh(&self) -> bool {
        self.primitives.pending_menu_focus.is_some()
    }

    pub(super) fn refresh_focus_scopes(&mut self, tree: &WidgetNode) {
        let scopes = open_focus_scopes(tree);
        let keys: HashSet<_> = scopes.iter().filter_map(|node| node.mesh_key()).collect();
        let previous = std::mem::take(&mut self.primitives.scopes);
        let mut restore = None;
        // If several scopes disappear together, restore the outermost opener.
        for (key, return_key) in &previous {
            if !keys.contains(key.as_str()) && restore.is_none() {
                restore = return_key.clone();
            }
        }
        if let Some(key) =
            restore.filter(|key| node_can_receive_interaction(tree, key, InteractionTarget::Focus))
        {
            self.apply_primitive_focus(Some(key));
        }
        self.leave_collapsed_details(tree);
        self.leave_removed_focus(tree);
        for scope in scopes {
            let Some(key) = scope.mesh_key() else {
                continue;
            };
            let saved = previous.iter().find(|(old, _)| old == key);
            let return_key = saved
                .map(|(_, key)| key.clone())
                .unwrap_or_else(|| self.focused_key.clone());
            self.primitives.scopes.push((key.to_owned(), return_key));
            if saved.is_none() && scope_allows_initial_focus(scope) {
                let target = initial_focus_target(tree, scope).or_else(|| Some(key.to_owned()));
                self.apply_primitive_focus(target);
            }
        }
        if let Some(key) = self.primitives.pending_menu_focus.take()
            && let Some(menu) = find_node_by_key(tree, &key)
            && let Some(item) = menu_items(tree, menu).first()
        {
            self.apply_primitive_focus(item.mesh_key().map(str::to_owned));
        }
        if let Some(scope) = active_modal_scope(tree)
            && !self
                .focused_key
                .as_deref()
                .is_some_and(|key| scope_contains(scope, key))
        {
            let target = initial_focus_target(tree, scope)
                .or_else(|| scope.mesh_key().map(str::to_owned));
            self.apply_primitive_focus(target);
        }
        let mut current_autofocus = HashSet::new();
        let mut newly_mounted_autofocus = None;
        collect_focusable_autofocus_keys(
            tree,
            tree,
            &self.primitives.seen_autofocus_keys,
            &mut current_autofocus,
            &mut newly_mounted_autofocus,
        );
        self.primitives.seen_autofocus_keys = current_autofocus;
        if self.deferred_script_focus.is_none()
            && let Some(key) = newly_mounted_autofocus
        {
            self.apply_primitive_focus(Some(key));
        }
    }

    /// Collapsing `<details>` around the focus moves it to the control that
    /// names them in `aria-controls`, else to the Tab stop before them.
    fn leave_collapsed_details(&mut self, tree: &WidgetNode) {
        let Some(focused) = self.focused_key.as_deref() else {
            return;
        };
        if node_can_receive_interaction(tree, focused, InteractionTarget::Focus) {
            return;
        }
        let Some(details) = collapsed_details_around(tree, focused) else {
            return;
        };
        let stops = mesh_core_interaction::collect_focus_traversal(tree);
        let target = controlling_stop(tree, &stops, details)
            .or_else(|| stop_before(tree, &stops, details));
        if target.is_some() {
            self.apply_primitive_focus(target);
        }
    }

    /// When a keyboard user's control goes away, as when a step of a card
    /// replaces another or a list row is dismissed, focus the first Tab stop
    /// of the closest container that is left instead of losing the focus. A
    /// disabled control is still there, and a closing popover returns the
    /// focus itself.
    fn leave_removed_focus(&mut self, tree: &WidgetNode) {
        let Some(focused) = self.focused_key.as_deref() else {
            return;
        };
        if self.focus_visible_key.as_deref() != Some(focused)
            || node_can_receive_interaction(tree, focused, InteractionTarget::Focus)
            || find_node_by_key(tree, focused)
                .is_some_and(|node| node.state.contains(NodeState::DISABLED))
        {
            return;
        }
        let mut target = None;
        for container in containers_around(tree, focused).into_iter().rev() {
            let popover = node_is_source(container, &["popover"]);
            if popover && !container.is_popover_open() {
                return;
            }
            target = first_stop_within(tree, container);
            if target.is_some() || popover {
                break;
            }
        }
        if target.is_some() {
            self.apply_primitive_focus(target);
        }
    }

    fn apply_primitive_focus(&mut self, key: Option<String>) {
        if self.focused_key == key {
            return;
        }
        self.primitives.consumed_keys.extend(
            self.keyboard_button_press_activations
                .iter()
                .map(|(_, key)| key.clone()),
        );
        self.keyboard_button_press_activations.clear();
        self.input_preedits.clear();
        self.focused_id = key.as_deref().map(runtime_node_id_for_key);
        self.focus_visible_id = self.focused_id;
        self.focused_key = key.clone();
        self.focus_visible_key = key;
        let mut transaction = self.interaction_state.begin();
        transaction.focus(self.focused_id, true);
        self.commit_interaction_delta(transaction);
        self.invalidate_interaction_restyle();
    }

    /// Whether the focus moved while `key` was held, as when Enter opened a
    /// popup. Its release must not activate the control that took the focus.
    pub(super) fn focus_left_held_key(&mut self, key: &str) -> bool {
        self.primitives
            .pressed_on
            .remove(key)
            .is_some_and(|pressed_on| pressed_on != self.focused_key)
    }

    pub(super) fn primitive_input(
        &mut self,
        tree: &WidgetNode,
        input: &ComponentInput,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        if let ComponentInput::KeyPressed { key, .. } = input {
            self.primitives
                .pressed_on
                .insert(key.clone(), self.focused_key.clone());
        }
        match input {
            ComponentInput::KeyReleased { key, .. }
                if self.primitives.consumed_keys.remove(key) =>
            {
                self.primitives.pressed_on.remove(key);
                return Ok(Some(Vec::new()));
            }
            ComponentInput::PointerButton {
                x,
                y,
                button,
                pressed,
            } if *button == mesh_core_wayland::PRIMARY_POINTER_BUTTON => {
                if !pressed && self.primitives.blocked_pointer {
                    self.primitives.blocked_pointer = false;
                    return Ok(Some(Vec::new()));
                }
                if *pressed {
                    if let Some(target) = mesh_core_interaction::find_focusable_at(tree, *x, *y)
                        && let Some(item) = find_node_by_key(tree, &target)
                        && menu_for_key(tree, &target).is_some()
                        && let Some(submenu) = nested_menu(item)
                        && let Some(key) = submenu.mesh_key()
                        && active_modal_scope(tree)
                            .is_none_or(|scope| scope_contains(scope, &target))
                    {
                        self.primitives.pending_menu_focus = Some(key.to_owned());
                        self.primitives.blocked_pointer = true;
                        return self
                            .set_disclosure_open(
                                tree,
                                key,
                                true,
                                disclosure::DisclosureReason::Trigger,
                            )
                            .map(Some);
                    }
                    let path =
                        mesh_core_interaction::find_node_path_at(tree, *x, *y).unwrap_or_default();
                    let scopes = open_focus_scopes(tree);
                    let dismissible = scopes.iter().rev().find(|scope| {
                        node_is_source(scope, &["dialog", "sheet"])
                            && scope.attributes.contains_key(Prop::Open)
                    });
                    let mut requests = Vec::new();
                    let mut dismissed = false;
                    if let Some(scope) = dismissible
                        && !scope
                            .mesh_key()
                            .is_some_and(|key| path.iter().any(|entry| entry == key))
                    {
                        requests.extend(self.set_disclosure_open(
                            tree,
                            scope.mesh_key().unwrap(),
                            false,
                            disclosure::DisclosureReason::Outside,
                        )?);
                        dismissed = true;
                    }
                    let outside_modal = active_modal_scope(tree).is_some_and(|scope| {
                        !scope
                            .mesh_key()
                            .is_some_and(|key| path.iter().any(|entry| entry == key))
                    });
                    if dismissed || outside_modal {
                        self.primitives.blocked_pointer = true;
                        return Ok(Some(requests));
                    }
                }
            }
            ComponentInput::KeyPressed { key, modifiers } if !modifiers.ctrl && !modifiers.alt => {
                if let Some(requests) = self.menu_key(tree, key)? {
                    self.primitives.consumed_keys.insert(key.clone());
                    return Ok(Some(requests));
                }
                if key == "Escape" {
                    if let Some(requests) = self.disclosure_escape(tree)? {
                        return Ok(Some(requests));
                    }
                    if let Some(scope) = open_focus_scopes(tree).into_iter().rev().find(|scope| {
                        node_is_source(scope, &["dialog", "sheet"])
                            && scope.attributes.contains_key(Prop::Open)
                    }) {
                        return self
                            .set_disclosure_open(
                                tree,
                                scope.mesh_key().unwrap(),
                                false,
                                disclosure::DisclosureReason::Escape,
                            )
                            .map(Some);
                    }
                }
            }
            ComponentInput::Char { ch } if !ch.is_control() => {
                return self.menu_typeahead(tree, &ch.to_string());
            }
            ComponentInput::TextInput { text } if !text.is_empty() => {
                return self.menu_typeahead(tree, text);
            }
            _ => {}
        }
        Ok(None)
    }

    fn focus_menu_entry(
        &mut self,
        tree: &WidgetNode,
        key: String,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        self.primitives.typeahead.clear();
        let requests = self.set_focus_target(tree, Some(key.clone()), true)?;
        self.reveal_keyboard_focus(tree, &key);
        self.invalidate_interaction_restyle();
        Ok(requests)
    }

    fn menu_key(
        &mut self,
        tree: &WidgetNode,
        key: &str,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        let Some(focused) = self.focused_key.clone() else {
            return Ok(None);
        };
        let Some(menu) = menu_for_key(tree, &focused) else {
            if key == "ArrowDown"
                && is_input_key(tree, &focused)
                && let Some(next) = self.disclosures.adjacent_tab_stop(tree, &focused, false)
                && menu_for_key(tree, &next).is_some()
            {
                return self.focus_menu_entry(tree, next).map(Some);
            }
            return Ok(None);
        };
        let items = menu_items(tree, menu);
        let Some(index) = items
            .iter()
            .position(|item| item.mesh_key() == Some(focused.as_str()))
        else {
            return Ok(None);
        };
        let rtl =
            menu.computed_style.text_direction == mesh_core_elements::style::TextDirection::Rtl;
        let wraps = menu.computed_style.direction == mesh_core_elements::style::FlexDirection::Row
            && menu.computed_style.flex_wrap != mesh_core_elements::style::FlexWrap::NoWrap;
        let columns = wraps.then(|| {
            items
                .iter()
                .take_while(|item| item.layout.y == items[0].layout.y)
                .count()
        });
        let input = KeyInput::new(key);
        let submenu = nested_menu(items[index]);
        let state = MenuState {
            index,
            count: items.len(),
            columns,
            rtl,
            has_submenu: submenu.is_some(),
            activation: Self::control_key_action(
                items[index],
                KeyPhase::Release,
                input,
                &self.settings.shell().keyboard,
            )
            .is_some(),
        };
        let Some(ElementBehaviorAction::Menu(action)) = dispatch_element_key(
            mesh_core_elements::ElementKind::Menu,
            ElementBehaviorState::Menu(state),
            input,
        ) else {
            return Ok(None);
        };
        match action {
            MenuAction::Focus { index, try_field } => {
                if try_field
                    && let Some(first) = items[0].mesh_key()
                    && let Some(prev) = self.disclosures.adjacent_tab_stop(tree, first, true)
                    && is_input_key(tree, &prev)
                {
                    return self.focus_menu_entry(tree, prev).map(Some);
                }
                let Some(key) = items[index].mesh_key() else {
                    return Ok(None);
                };
                self.focus_menu_entry(tree, key.to_owned()).map(Some)
            }
            MenuAction::OpenSubmenu => {
                let Some(subkey) = submenu.and_then(WidgetNode::mesh_key) else {
                    return Ok(None);
                };
                self.primitives.pending_menu_focus = Some(subkey.to_owned());
                let requests = self.set_disclosure_open(
                    tree,
                    subkey,
                    true,
                    disclosure::DisclosureReason::Keyboard,
                )?;
                self.invalidate_interaction_restyle();
                Ok(Some(requests))
            }
            MenuAction::CloseSubmenu { escape } => {
                let Some((parent, trigger)) = parent_menu_trigger(tree, menu) else {
                    return Ok(None);
                };
                let mut requests = self.set_focus_target(tree, Some(trigger), true)?;
                if menu.attributes.contains_key(Prop::Open) {
                    requests.extend(self.set_disclosure_open(
                        tree,
                        menu.mesh_key().unwrap(),
                        false,
                        if escape {
                            disclosure::DisclosureReason::Escape
                        } else {
                            disclosure::DisclosureReason::Keyboard
                        },
                    )?);
                }
                self.primitives.typeahead_menu = parent.mesh_key().map(str::to_owned);
                self.primitives.typeahead.clear();
                self.invalidate_interaction_restyle();
                Ok(Some(requests))
            }
            MenuAction::AwaitText => Ok(Some(Vec::new())),
        }
    }

    fn menu_typeahead(
        &mut self,
        tree: &WidgetNode,
        text: &str,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        let Some(focused) = self.focused_key.as_deref() else {
            return Ok(None);
        };
        let Some(menu) = menu_for_key(tree, focused) else {
            return Ok(None);
        };
        let items = menu_items(tree, menu);
        let Some(index) = items
            .iter()
            .position(|item| item.mesh_key() == Some(focused))
        else {
            return Ok(None);
        };
        // A printable activation binding also generates committed text.
        // Searching for it here would move focus before the release.
        if self.primitives.pressed_on.keys().any(|key| {
            mesh_core_interaction::key_matches_binding(key, text)
                && Self::control_key_action(
                    items[index],
                    KeyPhase::Release,
                    KeyInput::new(key),
                    &self.settings.shell().keyboard,
                )
                .is_some()
        }) {
            return Ok(Some(Vec::new()));
        }
        let now = mesh_core_scripting::clock::now();
        let menu_key = menu.mesh_key().map(str::to_owned);
        if self.primitives.typeahead_menu != menu_key
            || self
                .primitives
                .typed_at
                .is_none_or(|time| now.duration_since(time) > Duration::from_millis(700))
        {
            self.primitives.typeahead.clear();
        }
        self.primitives.typeahead_menu = menu_key;
        self.primitives.typed_at = Some(now);
        // Bound the search buffer even for an unbroken stream of input.
        if self.primitives.typeahead.len() + text.len() > 256 {
            self.primitives.typeahead.clear();
        }
        self.primitives.typeahead.extend(
            text.chars()
                .filter(|ch| !ch.is_control())
                .flat_map(char::to_lowercase)
                .take(64),
        );
        let buffer = &self.primitives.typeahead;
        let repeated = buffer
            .chars()
            .next()
            .is_some_and(|first| buffer.chars().all(|ch| ch == first));
        let query = if repeated {
            buffer.chars().next().unwrap().to_string()
        } else {
            buffer.clone()
        };
        let start = if query.chars().count() == 1 {
            index + 1
        } else {
            index
        };
        let target = (0..items.len())
            .map(|offset| items[(start + offset) % items.len()])
            .find(|item| menu_label(item).starts_with(&query))
            .and_then(|item| item.mesh_key())
            .map(str::to_owned);
        let requests = if target.is_some() {
            self.set_focus_target(tree, target, true)?
        } else {
            Vec::new()
        };
        self.invalidate_interaction_restyle();
        Ok(Some(requests))
    }
}

/// The surviving ancestors of `focused`, outermost first. Keys are paths, so
/// they are known even when the element itself is gone.
fn containers_around<'a>(tree: &'a WidgetNode, focused: &str) -> Vec<&'a WidgetNode> {
    let mut containers = vec![tree];
    let mut node = tree;
    while let Some(child) = node.children.iter().find(|child| {
        child
            .mesh_key()
            .is_some_and(|key| key != focused && input::focus_is_within(focused, key))
    }) {
        containers.push(child);
        node = child;
    }
    containers
}

fn first_stop_within(tree: &WidgetNode, container: &WidgetNode) -> Option<String> {
    mesh_core_interaction::collect_focus_traversal(tree)
        .into_iter()
        .find(|key| find_node_by_key(container, key).is_some())
}

/// The outermost collapsed `<details>` on the path to `focused`, which itself
/// may already be gone from the tree.
fn collapsed_details_around<'a>(node: &'a WidgetNode, focused: &str) -> Option<&'a WidgetNode> {
    if node.is_closed_container() && node_is_source(node, &["details", "accordion"]) {
        return Some(node);
    }
    node.children
        .iter()
        .filter(|child| {
            child
                .mesh_key()
                .is_none_or(|key| input::focus_is_within(focused, key))
        })
        .find_map(|child| collapsed_details_around(child, focused))
}

/// The focusable element whose `aria-controls` names `details`.
fn controlling_stop(tree: &WidgetNode, stops: &[String], details: &WidgetNode) -> Option<String> {
    stops
        .iter()
        .find(|key| {
            find_node_by_key(tree, key)
                .and_then(|node| node.attributes.get(Prop::AriaControls))
                .is_some_and(|targets| {
                    targets
                        .split_whitespace()
                        .any(|target| disclosure::node_matches_reference(details, target))
                })
        })
        .cloned()
}

/// The last of `stops` authored before `details`. Its own place in the visual
/// Tab order is gone with its layout.
fn stop_before(tree: &WidgetNode, stops: &[String], details: &WidgetNode) -> Option<String> {
    fn visit<'a>(
        node: &'a WidgetNode,
        stops: &[String],
        details: &WidgetNode,
        last: &mut Option<&'a str>,
    ) -> bool {
        if std::ptr::eq(node, details) {
            return true;
        }
        if let Some(key) = node.mesh_key()
            && stops.iter().any(|stop| stop == key)
        {
            *last = Some(key);
        }
        node.children
            .iter()
            .any(|child| visit(child, stops, details, last))
    }
    let mut last = None;
    visit(tree, stops, details, &mut last);
    last.map(str::to_owned)
}

/// `autofocus="false"` on a scope keeps focus where it was when it opens.
fn scope_allows_initial_focus(scope: &WidgetNode) -> bool {
    scope
        .attributes
        .get(mesh_core_elements::Prop::Autofocus)
        .is_none_or(|value| value != "false")
}

fn collect_focusable_autofocus_keys(
    root: &WidgetNode,
    node: &WidgetNode,
    seen: &HashSet<String>,
    current: &mut HashSet<String>,
    newly_mounted: &mut Option<String>,
) {
    if let Some(value) = node.attributes.get(mesh_core_elements::Prop::Autofocus)
        && value != "false"
        && let Some(key) = node.mesh_key()
        && node_can_receive_interaction(root, key, InteractionTarget::Focus)
    {
        if !seen.contains(key) && newly_mounted.is_none() {
            *newly_mounted = Some(key.to_owned());
        }
        current.insert(key.to_owned());
    }
    for child in &node.children {
        collect_focusable_autofocus_keys(root, child, seen, current, newly_mounted);
    }
}

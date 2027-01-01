use super::*;

mod caret;
mod deferred_focus;
mod focus;
pub(in crate::component) use deferred_focus::DeferredScriptFocus;
pub(in crate::component) use focus::FocusReveal;
mod keyboard;
pub(in crate::component) use keyboard::{KeyHintState, focus_is_within};
mod combobox;
pub(in crate::component) use combobox::{ComboboxKey, ComboboxRegistry};
mod widgets;
#[cfg(test)]
mod behavior_tests;

use focus::selectable_text_target_key;
#[cfg(test)]
use widgets::pointer_event_target_with_focus;
pub(in crate::component) use widgets::{LONG_PRESS_DELAY, PressedTargetSnapshot};

const WHEEL_PX_PER_AXIS_UNIT: f32 = 28.0 / mesh_core_wayland::WHEEL_AXIS_UNITS_PER_DETENT;
const MAX_TEXT_INPUT_SURROUNDING_BYTES: usize = 4000;

#[cfg(test)]
pub(crate) use keyboard::KeybindResolutionSource;
pub(in crate::component) use keyboard::ResolvedSurfaceShortcut;

fn point_in_bounds(x: f32, y: f32, (left, top, right, bottom): (f32, f32, f32, f32)) -> bool {
    x >= left && x <= right && y >= top && y <= bottom
}

/// Return the nodes that left and entered when moving between two root-to-leaf
/// hover paths. Tree paths can only share a prefix, so a single paired scan
/// replaces two quadratic set-difference scans and their temporary vectors.
fn hover_path_suffixes<'a>(
    previous_path: &'a [String],
    new_path: &'a [String],
) -> (&'a [String], &'a [String]) {
    let shared_prefix_len = previous_path
        .iter()
        .zip(new_path)
        .take_while(|(previous, new)| previous == new)
        .count();
    (
        &previous_path[shared_prefix_len..],
        &new_path[shared_prefix_len..],
    )
}

fn is_primary_press(input: &ComponentInput) -> bool {
    matches!(
        input,
        ComponentInput::PointerButton { button, pressed: true, .. }
            if *button == mesh_core_wayland::PRIMARY_POINTER_BUTTON
    )
}

impl FrontendSurfaceComponent {
    pub(in crate::component) fn text_input_state(
        &self,
    ) -> Option<mesh_core_frontend_shell_adapter::TextInputState> {
        let focused_key = self.focused_key.as_deref()?;
        let tree = self.last_tree.as_ref()?;
        // The shell asks on every turn; resolving the key walks the tree.
        let generation = self.retained_tree.generation();
        let cached = self
            .text_input_target
            .borrow()
            .as_ref()
            .filter(|(cached_generation, key, _)| {
                *cached_generation == generation && key.as_str() == focused_key
            })
            .map(|(_, _, target)| *target);
        let target = cached.unwrap_or_else(|| {
            let target = is_input_key(tree, focused_key)
                .then(|| {
                    find_node_by_key(tree, focused_key)
                        .map(|node| (node.id, node.is_masked_input()))
                })
                .flatten();
            *self.text_input_target.borrow_mut() =
                Some((generation, focused_key.to_owned(), target));
            target
        });
        let (node_id, masked) = target?;
        // A password never leaves the process as surrounding text: the input
        // method would otherwise see every character typed into it.
        if masked {
            return Some(mesh_core_frontend_shell_adapter::TextInputState {
                surrounding_text: String::new(),
                cursor: 0,
                anchor: 0,
                masked: true,
            });
        }
        let surrounding_text = self.input_values.get(&node_id).cloned().unwrap_or_default();
        let cursor = self
            .input_cursors
            .get(&node_id)
            .copied()
            .filter(|cursor| {
                *cursor <= surrounding_text.len() && surrounding_text.is_char_boundary(*cursor)
            })
            .unwrap_or(surrounding_text.len());
        let anchor = self
            .input_selection_anchor(node_id)
            .filter(|anchor| {
                *anchor <= surrounding_text.len() && surrounding_text.is_char_boundary(*anchor)
            })
            .unwrap_or(cursor);
        let (surrounding_text, cursor, anchor) = if surrounding_text.len()
            > MAX_TEXT_INPUT_SURROUNDING_BYTES
        {
            let mut start = cursor.saturating_sub(MAX_TEXT_INPUT_SURROUNDING_BYTES / 2);
            while start > 0 && !surrounding_text.is_char_boundary(start) {
                start -= 1;
            }
            let mut end = (start + MAX_TEXT_INPUT_SURROUNDING_BYTES).min(surrounding_text.len());
            while end > start && !surrounding_text.is_char_boundary(end) {
                end -= 1;
            }
            let cursor = cursor.saturating_sub(start);
            let anchor = anchor.clamp(start, end).saturating_sub(start);
            (surrounding_text[start..end].to_string(), cursor, anchor)
        } else {
            (surrounding_text, cursor, anchor)
        };
        Some(mesh_core_frontend_shell_adapter::TextInputState {
            surrounding_text,
            cursor,
            anchor,
            masked: false,
        })
    }

    pub(super) fn input_selection_anchor(&self, node_id: NodeId) -> Option<usize> {
        self.key_hints.input_selection_anchors.get(&node_id).copied()
    }

    pub(super) fn set_input_selection_anchor(&mut self, node_id: NodeId, anchor: Option<usize>) {
        if let Some(anchor) = anchor {
            self.key_hints.input_selection_anchors.insert(node_id, anchor);
        } else {
            self.key_hints.input_selection_anchors.remove(&node_id);
        }
    }

    pub(super) fn clear_input_selection_anchors(&mut self) {
        self.key_hints.input_selection_anchors.clear();
    }

    pub(super) fn ensure_input_value_seeded(&mut self, node: &WidgetNode) {
        if self.input_values.contains_key(&node.id) {
            return;
        }
        if let Some(authored) = node.attributes.get(mesh_core_elements::Prop::Value) {
            self.input_values.insert(node.id, authored.clone());
        }
    }

    pub(super) fn input_behavior_state<'a>(
        &'a self,
        node_id: NodeId,
    ) -> mesh_core_interaction::InputState<'a> {
        let value = self
            .input_values
            .get(&node_id)
            .map(String::as_str)
            .unwrap_or("");
        let cursor_byte = self
            .input_cursors
            .get(&node_id)
            .copied()
            .filter(|cursor| *cursor <= value.len() && value.is_char_boundary(*cursor))
            .unwrap_or(value.len());
        let selection_anchor_byte = self
            .input_selection_anchor(node_id)
            .filter(|anchor| *anchor <= value.len() && value.is_char_boundary(*anchor))
            .filter(|anchor| *anchor != cursor_byte);
        mesh_core_interaction::InputState {
            value,
            cursor_byte,
            selection_anchor_byte,
        }
    }

    pub(super) fn apply_input_edit(
        &mut self,
        node_id: NodeId,
        edit: mesh_core_interaction::InputEdit,
    ) -> String {
        if let Some(updated) = edit.value {
            self.input_values.insert(node_id, updated);
        }
        self.input_cursors.insert(node_id, edit.cursor_byte);
        self.set_input_selection_anchor(node_id, edit.selection_anchor_byte);
        self.input_values.get(&node_id).cloned().unwrap_or_default()
    }

    /// Insert text at the focused input's UTF-8 cursor, replacing any active
    /// selection, and return its new value. Cursor positions stay byte-based
    /// because that is the unit used by text-input-v3, but every mutation is
    /// kept on scalar boundaries.
    pub(super) fn insert_input_text(&mut self, node_id: NodeId, text: &str) -> String {
        let edit =
            mesh_core_interaction::apply_text_insert(self.input_behavior_state(node_id), text);
        self.apply_input_edit(node_id, edit)
    }

    /// Delete the requested UTF-8 byte ranges around the focused input's
    /// cursor. Invalid protocol lengths are clamped inward so a stale or
    /// malformed request cannot split a code point or delete more bytes than
    /// requested.
    pub(super) fn delete_input_text(
        &mut self,
        node_id: NodeId,
        before_bytes: usize,
        after_bytes: usize,
    ) -> String {
        let value = self.input_values.entry(node_id).or_default();
        let cursor = self.input_cursors.entry(node_id).or_insert(value.len());
        if *cursor > value.len() || !value.is_char_boundary(*cursor) {
            *cursor = value.len();
        }
        let cursor_position = *cursor;

        let mut start = cursor_position.saturating_sub(before_bytes);
        while start < cursor_position && !value.is_char_boundary(start) {
            start += 1;
        }

        let mut end = cursor_position.saturating_add(after_bytes).min(value.len());
        while end > cursor_position && !value.is_char_boundary(end) {
            end -= 1;
        }

        if start < end {
            value.replace_range(start..end, "");
            *cursor = start;
            self.key_hints.input_selection_anchors.remove(&node_id);
        }
        value.clone()
    }

    pub(in crate::component) fn handle_component_input(
        &mut self,
        theme: &Theme,
        width: u32,
        height: u32,
        input: ComponentInput,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let _span = tracing::debug_span!("handle_component_input", surface = %self.id()).entered();
        self.last_user_input = Some(mesh_core_scripting::clock::now());
        tracing::trace!(
            "[hover] handle_input called: id={} visible={} input={:?}",
            self.id(),
            self.visible,
            std::mem::discriminant(&input)
        );
        if !self.visible {
            return Ok(Vec::new());
        }
        let Some(input) = self.hold_input_for_deferred_focus(input) else {
            return Ok(Vec::new());
        };

        self.script_unit_scale = theme.ui_scale();
        self.child_hover_interactive = None;
        let tree = self
            .last_tree
            .take()
            .unwrap_or_else(|| self.build_tree(theme, width, height));
        let held = self.begin_held_tree_dispatch();
        self.dispatching_key_press = matches!(input, ComponentInput::KeyPressed { .. });
        let result = self.handle_component_input_with_tree(&tree, input);
        debug_assert!(
            self.last_tree.is_none(),
            "input dispatch must not replace the retained tree"
        );
        self.last_tree = Some(tree);
        self.end_held_tree_dispatch(held);
        let requests = result.and_then(|mut requests| {
            requests.extend(self.apply_element_actions()?);
            Ok(requests)
        });
        self.dispatching_key_press = false;
        requests
    }

    /// Write `characters` placeholders into the focused password field, or the
    /// first one laid out, and run its input handlers.
    pub(in crate::component) fn show_secret_length(
        &mut self,
        characters: usize,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        let Some(tree) = self.last_tree.take() else {
            return Ok(None);
        };
        let field = self
            .focused_key
            .as_deref()
            .and_then(|key| find_node_by_key(&tree, key))
            .filter(|node| is_password_field(node))
            .or_else(|| first_password_field(&tree))
            .and_then(|node| Some((node.id, node.mesh_key()?.to_owned())));
        let Some((node_id, key)) = field else {
            self.last_tree = Some(tree);
            return Ok(None);
        };
        let value = SECRET_PLACEHOLDER.to_string().repeat(characters);
        self.clear_selection();
        self.key_hints.input_selection_anchors.remove(&node_id);
        self.input_preedits.remove(&node_id);
        self.input_cursors.insert(node_id, value.len());
        self.input_values.insert(node_id, value.clone());
        self.invalidate_text_state();
        let held = self.begin_held_tree_dispatch();
        let result = self.dispatch_text_input_value_handlers(&tree, &key, &value);
        self.last_tree = Some(tree);
        self.end_held_tree_dispatch(held);
        let mut requests = result?;
        requests.extend(self.apply_element_actions()?);
        Ok(Some(requests))
    }

    pub(in crate::component) fn dispatch_child_surface_input(
        &mut self,
        root: &WidgetNode,
        offset: (f32, f32),
        input: ComponentInput,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if !self.visible {
            return Ok(Vec::new());
        }
        let tree = self.last_tree.take();
        let held = self.begin_held_tree_dispatch();
        self.child_input_offset = Some(offset);
        let left = matches!(input, ComponentInput::PointerLeave);
        let primary_press = is_primary_press(&input);
        let mut result = self.handle_component_input_with_tree(root, input);
        if primary_press
            && let Some(tree) = &tree
            && let Ok(requests) = &mut result
        {
            let observed = self.press_within(tree).and_then(|mut observed| {
                observed.extend(self.light_dismiss_pressed(tree)?);
                Ok(observed)
            });
            match observed {
                Ok(observed) => requests.extend(observed),
                Err(error) => result = Err(error),
            }
        }
        self.child_hover_interactive = Some(
            !left && self.pointer_event_target_key(root, self.hovered_pos.0, self.hovered_pos.1)
                .is_some(),
        );
        self.child_input_offset = None;
        self.last_tree = tree;
        self.end_held_tree_dispatch(held);
        let mut requests = result?;
        requests.extend(self.apply_element_actions()?);
        Ok(requests)
    }

    /// Run the popover disclosure controller around ordinary input dispatch:
    /// presses and keys it consumes or observes first, hover-path changes
    /// after the path has been updated.
    fn handle_component_input_with_tree(
        &mut self,
        tree: &WidgetNode,
        input: ComponentInput,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if self.surface_exiting
            && matches!(
                input,
                ComponentInput::PointerButton { .. }
                    | ComponentInput::Scroll { .. }
                    | ComponentInput::TwoFingerScroll { .. }
                    | ComponentInput::TouchDown { .. }
                    | ComponentInput::TouchMove { .. }
                    | ComponentInput::TouchUp { .. }
            )
        {
            return Ok(Vec::new());
        }
        let mut requests = Vec::new();
        // Compositors may deliver a press with no motion since the surface
        // regained pointer focus (a popup grab ending under a resting
        // pointer). Hover-driven state such as the disclosure trigger must
        // then follow the press position rather than the last motion.
        match input {
            ComponentInput::PointerButton { x, y, pressed: true, .. }
                if is_primary_press(&input) =>
            {
                self.note_activated_element(tree, Some((x, y)));
            }
            ComponentInput::KeyPressed { .. } => self.note_activated_element(tree, None),
            _ => {}
        }
        if let ComponentInput::PointerButton {
            x,
            y,
            pressed: true,
            ..
        } = input
            && (self.hovered_event_path.is_empty() || self.hovered_pos != (x, y))
        {
            requests.extend(
                self.handle_component_input_with_tree(tree, ComponentInput::PointerMove { x, y })?,
            );
        }
        if matches!(input, ComponentInput::PointerButton { pressed: true, .. }) {
            // A press acts on the control; its tooltip has done its job and
            // must not linger over whatever the press opens.
            self.dismiss_hovered_tooltip();
        }
        if matches!(input, ComponentInput::KeyPressed { .. } | ComponentInput::PointerButton { pressed: true, .. }) {
            let focus = matches!(input, ComponentInput::KeyPressed { .. })
                .then(|| self.focused_key.as_deref()).flatten();
            self.disclosures.cancel_pointer_menu_intent(tree, focus);
        }
        if let Some(primitive) = self.primitive_input(tree, &input)? {
            requests.extend(primitive);
            return Ok(requests);
        }
        if self.child_input_offset.is_none() && is_primary_press(&input) {
            requests.extend(self.press_within(tree)?);
            requests.extend(self.light_dismiss_pressed(tree)?);
        }
        if let ComponentInput::KeyPressed { key, modifiers } = &input {
            match self.combobox_key_pressed(tree, key, *modifiers)? {
                ComboboxKey::Pass => {}
                ComboboxKey::Done(handled) => {
                    requests.extend(handled);
                    self.clear_selection();
                    self.invalidate_interaction_restyle();
                    return Ok(requests);
                }
                ComboboxKey::Then(handled) => requests.extend(handled),
            }
        }
        // Only real pointer motion moves a combobox's active option, so a
        // list scrolling under a resting pointer leaves it alone.
        let combobox_hover = (matches!(input, ComponentInput::PointerMove { .. })
            && !self.comboboxes.is_empty())
        .then(|| self.hovered_event_path.clone());
        if !self.disclosures.has_entries() {
            requests.extend(self.dispatch_component_input_with_tree(tree, input)?);
            if combobox_hover.is_some_and(|path| path != self.hovered_event_path) {
                self.combobox_pointer_moved(tree);
            }
            return Ok(requests);
        }
        let primary = mesh_core_wayland::PRIMARY_POINTER_BUTTON;
        let mut moved_focus = false;
        match &input {
            ComponentInput::PointerButton {
                button,
                pressed: true,
                ..
            } if *button == primary => {
                requests.extend(self.disclosure_pointer_pressed(tree)?);
            }
            ComponentInput::KeyPressed { key, modifiers } if !modifiers.ctrl && !modifiers.alt => {
                if key == "Escape" {
                    if let Some(escape) = self.disclosure_escape(tree)? {
                        self.clear_selection();
                        self.invalidate_interaction_restyle();
                        return Ok(escape);
                    }
                } else if key == "Tab" {
                    moved_focus = true;
                } else if let Some(focused_key) = self.normalized_focused_key(tree) {
                    // Enter and Space are text entry in a field.
                    let activation = !is_input_key(tree, &focused_key)
                        && mesh_core_interaction::key_matches_any_binding(
                            key,
                            &self.current_keyboard_settings().button_activation_keys,
                        );
                    if let Some(toggled) =
                        self.disclosure_trigger_key(tree, &focused_key, key, activation)?
                    {
                        if activation {
                            self.disclosures.record_key_press(&focused_key, key);
                        }
                        self.invalidate_interaction_restyle();
                        return Ok(toggled);
                    }
                }
            }
            ComponentInput::KeyReleased { key, modifiers }
                if !modifiers.ctrl
                    && !modifiers.alt
                    && mesh_core_interaction::key_matches_any_binding(
                        key,
                        &self.current_keyboard_settings().button_activation_keys,
                    ) =>
            {
                // Like buttons, a trigger activates on release only when its
                // press was not already handled.
                if let Some(focused_key) = self
                    .normalized_focused_key(tree)
                    .filter(|key| !is_input_key(tree, key))
                {
                    if self.disclosures.take_key_press(&focused_key, key) {
                        return Ok(Vec::new());
                    }
                    if let Some(toggled) =
                        self.disclosure_trigger_key(tree, &focused_key, key, true)?
                    {
                        self.invalidate_interaction_restyle();
                        return Ok(toggled);
                    }
                }
            }
            _ => {}
        }
        let hover_input = matches!(
            input,
            ComponentInput::PointerMove { .. } | ComponentInput::PointerLeave
        );
        let released = matches!(
            input,
            ComponentInput::PointerButton { button, pressed: false, .. } if button == primary
        );
        let previous_pos = self.hovered_pos;
        let previous_path = hover_input.then(|| self.hovered_event_path.clone());
        requests.extend(self.dispatch_component_input_with_tree(tree, input)?);
        if released {
            self.disclosure_pointer_released();
        }
        if combobox_hover.is_some_and(|path| path != self.hovered_event_path) {
            self.combobox_pointer_moved(tree);
        }
        if let Some(previous_path) = previous_path
            && (previous_path != self.hovered_event_path || (previous_pos != self.hovered_pos && self.disclosures.pending_menu_open()))
        {
            requests.extend(self.update_disclosure_hover(tree, &previous_path, previous_pos)?);
        }
        if moved_focus {
            requests.extend(self.disclosure_focus_moved(tree)?);
        }
        Ok(requests)
    }

    fn dispatch_component_input_with_tree(
        &mut self,
        tree: &WidgetNode,
        input: ComponentInput,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        self.reconcile_interaction_state(tree);
        match input {
            ComponentInput::PointerButton {
                x,
                y,
                button,
                pressed,
            } => {
                // Auxiliary presses are opt-in. Never start a primary drag,
                // change focus or synthesize an activation for these buttons.
                if button != mesh_core_wayland::PRIMARY_POINTER_BUTTON {
                    if pressed {
                        let hit = mesh_core_interaction::pointer_press_hit_pruned(
                            tree,
                            x,
                            y,
                            self.painted_extents()
                                .as_ref()
                                .map(|extents| extents as &dyn mesh_core_interaction::PaintedExtents),
                        );
                        if let Some(target) = hit.target
                            && target.node.event_handlers.contains_key("auxdown")
                        {
                            let mut event = self.build_click_event_for_button(
                                tree,
                                target.key,
                                Some(target.node),
                                target.bounds,
                                x,
                                y,
                                button,
                            );
                            event["type"] = serde_json::json!("auxdown");
                            return self.call_resolved_node_handler(target.node, "auxdown", &[event]);
                        }
                    }
                    return Ok(Vec::new());
                }
                if !pressed && self.active_scrollbar_drag.take().is_some() {
                    self.release_scrollbar_drag(Some(button));
                    self.invalidate_paint();
                    return Ok(Vec::new());
                }
                if pressed {
                    if let Some(hit) = find_scrollbar_at(tree, x, y) {
                        self.scroll_animations.remove(&hit.node_id);
                        self.scroll_inertia.remove(&hit.node_id);
                        let pointer = hit.pointer_coordinate;
                        if hit.on_thumb {
                            self.stage_scrollbar_press(hit.node_id, button);
                            self.active_scrollbar_drag = Some(ScrollbarDragState {
                                node_id: hit.node_id,
                                axis: hit.axis,
                                axis_direction: hit.axis_direction,
                                grab_offset: pointer - hit.thumb_start,
                                track_start: hit.track_start,
                                track_extent: hit.track_extent,
                                thumb_extent: hit.thumb_extent,
                                max_scroll: hit.max_scroll,
                            });
                        } else {
                            self.claim_scroll_owner(hit.node_id);
                            let thumb_range = (hit.track_extent - hit.thumb_extent).max(0.0);
                            let ratio = if thumb_range <= f32::EPSILON {
                                0.0
                            } else {
                                ((pointer - hit.track_start - hit.thumb_extent / 2.0) / thumb_range)
                                    .clamp(0.0, 1.0)
                            };
                            let current = self
                                .scroll_offsets
                                .get(&hit.node_id)
                                .copied()
                                .unwrap_or_default();
                            let mut target = current;
                            match hit.axis {
                                ScrollbarAxis::Horizontal => target.x = ratio * hit.max_scroll,
                                ScrollbarAxis::Vertical => target.y = ratio * hit.max_scroll,
                            }
                            self.apply_scroll_target(
                                hit.node_id,
                                current,
                                target,
                                &serde_json::json!({ "smooth": true, "duration": 180 }),
                            );
                        }
                        self.invalidate(ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS);
                        return Ok(Vec::new());
                    }

                    if let Some(selection_key) = selectable_text_target_key(tree, x, y) {
                        let requests = self.set_focus_target(tree, None, false)?;
                        self.pointer_down_id = None;
                        self.pointer_down_bounds = None;
                        self.pointer_down_target = None;
                        self.active_slider_id = None;
                        self.begin_text_selection(selection_key, x, y);
                        self.invalidate_paint();
                        return Ok(requests);
                    }

                    self.clear_selection();
                    let press_hit = mesh_core_interaction::pointer_press_hit_pruned(
                        tree,
                        x,
                        y,
                        self.painted_extents()
                            .as_ref()
                            .map(|extents| extents as &dyn mesh_core_interaction::PaintedExtents),
                    );
                    // A press in a combobox's list box leaves focus in its field.
                    let keeps_focus = self.combobox_press_keeps_focus();
                    if let Some(target) = press_hit.target {
                        let node_key = target.key.to_owned();
                        let focusable_key = if keeps_focus {
                            self.focused_key.clone()
                        } else {
                            press_hit.focusable.map(|hit| hit.key.to_owned())
                        };
                        self.pointer_down_id = Some(target.node.id);
                        self.pointer_down_bounds = Some(target.bounds);
                        self.pointer_down_target = Some(self.pressed_target_snapshot(
                            &node_key,
                            target.node,
                            target.bounds,
                        ));
                        let focus_id = if keeps_focus {
                            self.focused_id
                        } else {
                            focusable_key
                                .as_deref()
                                .and_then(|key| find_node_by_key(tree, key).map(|node| node.id))
                        };
                        let focus_visible = if keeps_focus {
                            self.focus_visible_key.is_some()
                        } else {
                            focusable_key
                                .as_deref()
                                .is_some_and(|key| self.pointer_focus_visible_for_key(tree, key))
                        };
                        let input_was_focused = self.focused_key.as_deref() == Some(node_key.as_str());
                        self.stage_pointer_press(target.node.id, button, focus_id, focus_visible);
                        let mut requests = self.apply_focus_target_after_transaction(
                            tree,
                            focusable_key,
                            focus_visible,
                        )?;

                        if target.node.event_handlers.contains_key("pointerdown") {
                            let mut event = self.build_click_event_for_button(
                                tree,
                                &node_key,
                                Some(target.node),
                                target.bounds,
                                x,
                                y,
                                button,
                            );
                            event["type"] = serde_json::json!("pointerdown");
                            requests.extend(self.call_resolved_node_handler(
                                target.node,
                                "pointerdown",
                                &[event],
                            )?);
                        }

                        if target.node.tag == "slider" {
                            self.active_slider_id = Some(target.node.id);
                            self.slider_press_glides = true;
                            self.update_slider_from_bounds(
                                target.node,
                                target.bounds,
                                x,
                                y,
                            );
                            if target.node.event_handlers.contains_key("change")
                                && let Some(value) = self.slider_value(tree, &node_key)
                            {
                                requests.extend(self.call_node_handler(
                                    tree,
                                    &node_key,
                                    "change",
                                    &[serde_json::json!(value)],
                                )?);
                            } else {
                                self.invalidate_interaction_restyle();
                            }
                        } else {
                            self.active_slider_id = None;
                            if target.node.tag == "input" {
                                self.place_input_caret_at(
                                    target.node,
                                    target.bounds.0,
                                    x,
                                    false,
                                    input_was_focused,
                                );
                            }
                            if node_is_source(target.node, &["option"]) {
                                requests.extend(self.activate_option_choice_for_node(
                                    tree,
                                    &node_key,
                                    target.node,
                                )?);
                            } else if node_is_source(target.node, &["radio"]) {
                                requests.extend(self.activate_radio_choice_for_node(
                                    tree,
                                    &node_key,
                                    target.node,
                                )?);
                            } else if node_is_source(target.node, &["switch", "checkbox"])
                                || matches!(target.node.tag.as_str(), "switch" | "checkbox")
                            {
                                let value = self.toggle_checked_value_for_node(target.node);
                                requests.extend(self.call_node_handler(
                                    tree,
                                    &node_key,
                                    "change",
                                    &[serde_json::json!(value)],
                                )?);
                            }
                        }

                        self.invalidate_interaction_restyle();
                        if !requests.is_empty() {
                            return Ok(requests);
                        }
                    } else if keeps_focus {
                        self.pointer_down_id = None;
                        self.pointer_down_bounds = None;
                        self.pointer_down_target = None;
                        self.active_slider_id = None;
                    } else {
                        self.release_pointer_and_focus(Some(button));
                        let requests =
                            self.apply_focus_target_after_transaction(tree, None, false)?;
                        self.pointer_down_id = None;
                        self.pointer_down_bounds = None;
                        self.pointer_down_target = None;
                        self.active_slider_id = None;
                        self.invalidate_interaction_restyle();
                        if !requests.is_empty() {
                            return Ok(requests);
                        }
                    }
                } else {
                    let pointer_requests =
                        self.dispatch_captured_pointer_handler(tree, "pointerup", x, y)?;
                    self.release_pointer_capture(Some(button));
                    let mut requests = pointer_requests;
                    if let Some(slider_key) = self
                        .active_slider_id
                        .and_then(|node_id| find_node_by_id(tree, node_id))
                        .and_then(WidgetNode::mesh_key)
                        .map(str::to_owned)
                        && let Some(value) = self.slider_value(tree, &slider_key)
                        && find_event_handler(tree, &slider_key, "release").is_some()
                    {
                        requests.extend(self.call_node_handler(
                            tree,
                            &slider_key,
                            "release",
                            &[serde_json::json!(value)],
                        )?);
                    }

                    self.end_text_selection_drag();

                    if self.selection.is_some() && self.pointer_down_id.is_none() {
                        self.invalidate_paint();
                        return Ok(requests);
                    }

                    let captured_click_key = self.captured_release_key(tree, x, y);
                    if let Some(node_key) = captured_click_key {
                        if let Some(pressed_target) = self
                            .pointer_down_target
                            .clone()
                            .filter(|target| target.key == node_key)
                        {
                            let click_event = self.build_click_event_for_pressed_target_button(
                                tree,
                                &pressed_target,
                                x,
                                y,
                                button,
                            );
                            if pressed_target.activation_item {
                                requests.extend(self.dispatch_pressed_activation_handlers(
                                    &pressed_target,
                                    click_event,
                                )?);
                            } else if pressed_target.click_handler.is_some() {
                                requests.extend(
                                    self.call_pressed_click_handler(&pressed_target, click_event)?,
                                );
                            }
                        } else if let Some(target) = find_node_by_key(tree, &node_key) {
                            let bounds = self
                                .pointer_down_bounds
                                .or_else(|| find_node_bounds_by_key(tree, &node_key, 0.0, 0.0))
                                .unwrap_or((0.0, 0.0, 0.0, 0.0));
                            let click_event = self.build_click_event_for_button(
                                tree,
                                &node_key,
                                Some(target),
                                bounds,
                                x,
                                y,
                                button,
                            );
                            if node_is_source(
                                target,
                                &["menu-item", "command-item", "preference-row"],
                            ) || node_is_source(target, &["tab", "list-item"])
                            {
                                requests.extend(self.dispatch_resolved_activation_handlers(
                                    tree,
                                    &node_key,
                                    target,
                                    click_event,
                                )?);
                            } else if target.event_handlers.contains_key("click") {
                                requests.extend(self.call_resolved_node_handler(
                                    target,
                                    "click",
                                    &[click_event],
                                )?);
                            }
                        }
                        if !self.comboboxes.is_empty() {
                            requests.extend(self.combobox_option_clicked(tree, &node_key)?);
                        }
                    }
                    self.pointer_down_id = None;
                    self.pointer_down_bounds = None;
                    self.pointer_down_target = None;
                    self.active_slider_id = None;
                    self.invalidate_interaction_restyle();
                    if !requests.is_empty() {
                        return Ok(requests);
                    }
                }
            }
            ComponentInput::PointerMove { x, y } => {
                if self.active_slider_id.is_none()
                    && self.active_scrollbar_drag.is_none()
                    && self.pointer_down_target.as_ref().is_some_and(|target| {
                        find_node_by_key(tree, &target.key)
                            .is_some_and(|node| node.event_handlers.contains_key("pointermove"))
                    })
                {
                    return self.dispatch_captured_pointer_handler(tree, "pointermove", x, y);
                }
                if let Some(drag) = self.active_scrollbar_drag {
                    let pointer = x * drag.axis_direction.0 + y * drag.axis_direction.1;
                    let thumb_range = (drag.track_extent - drag.thumb_extent).max(0.0);
                    let ratio = if thumb_range <= f32::EPSILON {
                        0.0
                    } else {
                        ((pointer - drag.grab_offset - drag.track_start) / thumb_range)
                            .clamp(0.0, 1.0)
                    };
                    let mut offset = self
                        .scroll_offsets
                        .get(&drag.node_id)
                        .copied()
                        .unwrap_or_default();
                    match drag.axis {
                        ScrollbarAxis::Horizontal => offset.x = ratio * drag.max_scroll,
                        ScrollbarAxis::Vertical => offset.y = ratio * drag.max_scroll,
                    }
                    self.scroll_offsets.insert(drag.node_id, offset);
                    self.scroll_animations.remove(&drag.node_id);
                    self.scroll_inertia.remove(&drag.node_id);
                    self.invalidate(ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS);
                    return Ok(Vec::new());
                }

                if let Some(slider_key) = self
                    .active_slider_id
                    .and_then(|node_id| find_node_by_id(tree, node_id))
                    .and_then(WidgetNode::mesh_key)
                    .map(str::to_owned)
                {
                    if let Some(slider) = find_node_by_key(tree, &slider_key) {
                        fn collect_parts(node: &WidgetNode, ids: &mut HashSet<NodeId>) {
                            if matches!(node.control_part(), Some(mesh_core_elements::ControlPart::SliderLead | mesh_core_elements::ControlPart::SliderFill)) {
                                ids.insert(node.id);
                            }
                            for child in &node.children { collect_parts(child, ids); }
                        }
                        collect_parts(slider, &mut self.slider_snap_nodes);
                    }
                    let before = self.slider_value(tree, &slider_key);
                    self.update_slider_from_position(tree, &slider_key, x, y);
                    let mut requests = Vec::new();
                    let value = self.slider_value(tree, &slider_key);
                    if value != before {
                        self.slider_press_glides = false;
                    }
                    if let Some(value) = value {
                        if find_event_handler(tree, &slider_key, "change").is_some() {
                            requests.extend(self.call_node_handler(
                                tree,
                                &slider_key,
                                "change",
                                &[serde_json::json!(value)],
                            )?);
                        }
                        // Handler dispatch already selects narrow script invalidation when
                        // reactive state changed. The slider's retained value still needs the
                        // interaction restyle path when the handler only emits an effect.
                        self.invalidate_interaction_restyle();
                    }
                    if !requests.is_empty() {
                        return Ok(requests);
                    }
                }

                if self.selection.is_some() {
                    self.update_text_selection_focus(x, y);
                    self.invalidate_paint();
                }
                if let Some(pressed) = self.pointer_down_target.as_ref()
                    && self.pointer_down_id.is_some()
                    && self.focused_key.as_deref() == Some(pressed.key.as_str())
                    && let Some((left, ..)) = self.pointer_down_bounds
                    && let Some(node) = find_node_by_key(tree, &pressed.key)
                    && node.tag == "input"
                {
                    self.place_input_caret_at(node, left, x, true, true);
                }

                // Update hover state for CSS :hover and the tooltip system.
                self.hovered_pos = (x, y);
                let mut pointer_hit = mesh_core_interaction::pointer_hit_test_pruned(
                    tree,
                    x,
                    y,
                    self.painted_extents()
                        .as_ref()
                        .map(|extents| extents as &dyn mesh_core_interaction::PaintedExtents),
                );
                let mut new_event_path = pointer_hit
                    .as_mut()
                    .map(|hit| std::mem::take(&mut hit.path))
                    .unwrap_or_default();
                if let Some(retained) = mesh_core_interaction::retain_hover_path(
                    tree,
                    &self.hovered_event_path,
                    &new_event_path,
                    x,
                    y,
                ) {
                    new_event_path = retained;
                }
                let new_key = new_event_path.last().cloned();
                // Both paths are always written together, so an unchanged key
                // path already has its ids.
                let new_path = if new_event_path == self.hovered_event_path {
                    self.hovered_path.clone()
                } else {
                    new_event_path
                        .iter()
                        .map(|key| runtime_node_id_for_key(key))
                        .collect::<Vec<_>>()
                };
                tracing::trace!(
                    "[hover] pointer=({x:.1},{y:.1}) path={:?} hit={:?} prev={:?}",
                    new_event_path,
                    new_key,
                    self.hovered_key
                );
                if new_key != self.hovered_key || new_path != self.hovered_path {
                    let previous_tooltip = self.hovered_tooltip.clone();
                    let next_tooltip = pointer_hit
                        .as_ref()
                        .and_then(|hit| hit.tooltip.clone())
                        .filter(|(owner, _)| !self.disclosures.suppresses_tooltip(owner));
                    let tooltip_may_change = previous_tooltip.is_some()
                        || next_tooltip.is_some()
                        || self.tooltip_visible
                        || self.last_tooltip_damage.is_some();
                    let same_tooltip_owner = previous_tooltip
                        .as_ref()
                        .zip(next_tooltip.as_ref())
                        .is_some_and(|((previous_owner, _), (next_owner, _))| {
                            previous_owner == next_owner
                        });
                    self.hovered_key = new_key.clone();
                    let previous_event_path = std::mem::take(&mut self.hovered_event_path);
                    self.hovered_tooltip = next_tooltip.clone();
                    self.tooltip_target_cache.clear();
                    // Store the hovered element's bounds for tooltip positioning.
                    // Use the tooltip owner's bounds when available; fall back to
                    // the hovered node itself.
                    self.hovered_element_bounds = pointer_hit.as_ref().map(|hit| hit.bounds);
                    // Preserve an already-running tooltip when moving between a
                    // tooltip owner and descendants that inherit that tooltip.
                    if same_tooltip_owner {
                        if self.hover_start.is_none() {
                            self.hover_start = Some(mesh_core_scripting::clock::now());
                            self.tooltip_visible = false;
                        }
                    } else {
                        self.hover_start = next_tooltip.map(|_| mesh_core_scripting::clock::now());
                        self.tooltip_visible = false;
                        self.tooltip_appeared_at = None;
                    }
                    // Hover changes don't mutate script state — flag the surface
                    // for a style-only repaint so paint() can reuse the cached
                    // widget tree instead of re-running Luau scripts.
                    self.invalidate_hover_change(tooltip_may_change);
                    // Dispatch pointerenter/pointerleave to any script handlers on
                    // the entered/left nodes (e.g. hover-to-open popovers).
                    let hover_result = self.dispatch_hover_transition_handlers(
                        tree,
                        &previous_event_path,
                        &new_event_path,
                        x,
                        y,
                    );
                    self.hovered_path = new_path;
                    self.hovered_event_path = new_event_path;
                    let hover_requests = hover_result?;
                    if !hover_requests.is_empty() {
                        return Ok(hover_requests);
                    }
                }
            }
            ComponentInput::PointerLeave => {
                let had_hover_state = self.hovered_key.is_some()
                    || !self.hovered_path.is_empty()
                    || self.hover_start.is_some();
                self.hovered_path.clear();
                let previous_event_path = std::mem::take(&mut self.hovered_event_path);
                if had_hover_state {
                    let tooltip_may_change = self.hovered_tooltip.is_some()
                        || self.tooltip_visible
                        || self.last_tooltip_damage.is_some();
                    self.hovered_key = None;
                    self.hovered_tooltip = None;
                    self.hover_start = None;
                    self.tooltip_visible = false;
                    self.hovered_element_bounds = None;
                    self.tooltip_target_cache.clear();
                    self.tooltip_appeared_at = None;
                    self.invalidate_hover_change(tooltip_may_change);
                }
                // The pointer left the whole surface — fire pointerleave/mouseleave
                // on everything that was hovered so popovers can close themselves.
                let (x, y) = self.child_input_offset.unwrap_or_default();
                let leave_requests = self.dispatch_hover_transition_handlers(
                    tree,
                    &previous_event_path,
                    &[],
                    x,
                    y,
                )?;
                if !leave_requests.is_empty() {
                    return Ok(leave_requests);
                }
            }
            ComponentInput::Scroll { x, y, dx, dy } => {
                let inner_region_moves = self.scroll_region_inside_handler_moves(
                    tree,
                    x,
                    y,
                    dx * WHEEL_PX_PER_AXIS_UNIT,
                    dy * WHEEL_PX_PER_AXIS_UNIT,
                );
                if !inner_region_moves
                    && let Some(requests) = self.dispatch_scroll_handler(tree, x, y, dx, dy)?
                {
                    return Ok(requests);
                }

                if let Some(scroll_hit) = find_scrollable_at_with_limits(tree, x, y) {
                    self.claim_scroll_owner(scroll_hit.node_id);
                    self.scroll_inertia.remove(&scroll_hit.node_id);
                    let current = self
                        .scroll_offsets
                        .get(&scroll_hit.node_id)
                        .copied()
                        .unwrap_or_default();
                    let base = self
                        .scroll_animations
                        .get(&scroll_hit.node_id)
                        .map(|animation| animation.target)
                        .unwrap_or(current);
                    let target = ScrollOffsetState {
                        x: (base.x - dx * WHEEL_PX_PER_AXIS_UNIT).clamp(0.0, scroll_hit.max_x),
                        y: (base.y - dy * WHEEL_PX_PER_AXIS_UNIT).clamp(0.0, scroll_hit.max_y),
                    };
                    if self.apply_scroll_target(
                        scroll_hit.node_id,
                        current,
                        target,
                        &serde_json::json!({ "smooth": true, "duration": 140 }),
                    ) {
                        self.invalidate(ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS);
                    }
                }
            }
            ComponentInput::TwoFingerScroll { x, y, dx, dy } => {
                if let Some(requests) =
                    self.dispatch_two_finger_scroll_handler(tree, x, y, dx, dy)?
                {
                    return Ok(requests);
                }
                if self.scroll_region_inside_handler_moves(tree, x, y, dx, dy) {
                    self.finger_scroll_steps = None;
                } else if let Some(requests) =
                    self.dispatch_finger_scroll_steps(tree, x, y, dx, dy)?
                {
                    return Ok(requests);
                }

                // A surface that does not opt into `ontwofingerscroll` keeps
                // the existing continuous-scroll behavior.
                if let Some(scroll_hit) = find_scrollable_at_with_limits(tree, x, y) {
                    self.claim_scroll_owner(scroll_hit.node_id);
                    let now = mesh_core_scripting::clock::now();
                    self.scroll_animations.remove(&scroll_hit.node_id);
                    let published = self
                        .scroll_offsets
                        .get(&scroll_hit.node_id)
                        .copied()
                        .unwrap_or_default();
                    // Finger deltas are fractional. The unsnapped position
                    // lives in the gesture's inertia record; the published
                    // offset lands on device pixels, like momentum frames.
                    let scale = self.paint_scale.max(f32::EPSILON);
                    let snap = |value: f32, max: f32| {
                        if value >= max {
                            max
                        } else {
                            (value * scale).round() / scale
                        }
                    };
                    let current = self
                        .scroll_inertia
                        .get(&scroll_hit.node_id)
                        .map(|inertia| inertia.position)
                        .filter(|position| {
                            snap(position.x, scroll_hit.max_x) == published.x
                                && snap(position.y, scroll_hit.max_y) == published.y
                        })
                        .unwrap_or(published);
                    let next = ScrollOffsetState {
                        x: (current.x - dx).clamp(0.0, scroll_hit.max_x),
                        y: (current.y - dy).clamp(0.0, scroll_hit.max_y),
                    };
                    let moved = ScrollOffsetState {
                        x: next.x - current.x,
                        y: next.y - current.y,
                    };
                    let next_published = if self.motion_policy.reduced_motion {
                        next
                    } else {
                        ScrollOffsetState {
                            x: snap(next.x, scroll_hit.max_x),
                            y: snap(next.y, scroll_hit.max_y),
                        }
                    };
                    if moved.x.abs() > f32::EPSILON || moved.y.abs() > f32::EPSILON {
                        let previous = self
                            .scroll_inertia
                            .get(&scroll_hit.node_id)
                            .copied()
                            .filter(|inertia| {
                                now.saturating_duration_since(inertia.last_input)
                                    <= Duration::from_millis(80)
                            });
                        let sample_seconds = previous
                            .map(|inertia| {
                                now.saturating_duration_since(inertia.last_input)
                                    .as_secs_f32()
                                    .clamp(0.008, 0.05)
                            })
                            .unwrap_or(1.0 / 60.0);
                        let sample = ScrollOffsetState {
                            x: (moved.x / sample_seconds).clamp(-5_000.0, 5_000.0),
                            y: (moved.y / sample_seconds).clamp(-5_000.0, 5_000.0),
                        };
                        let blend_axis = |old: f32, new: f32| {
                            if old * new <= 0.0 {
                                new
                            } else {
                                old * 0.6 + new * 0.4
                            }
                        };
                        let old_velocity =
                            previous.map(|inertia| inertia.velocity).unwrap_or_default();
                        let offset_changed =
                            next_published.x != published.x || next_published.y != published.y;
                        self.scroll_offsets.insert(scroll_hit.node_id, next_published);
                        if !self.motion_policy.reduced_motion {
                            self.scroll_inertia.insert(
                                scroll_hit.node_id,
                                ScrollInertia {
                                    velocity: ScrollOffsetState {
                                        x: if moved.x.abs() <= f32::EPSILON {
                                            0.0
                                        } else {
                                            blend_axis(old_velocity.x, sample.x)
                                        },
                                        y: if moved.y.abs() <= f32::EPSILON {
                                            0.0
                                        } else {
                                            blend_axis(old_velocity.y, sample.y)
                                        },
                                    },
                                    position: next,
                                    samples: previous
                                        .map(|inertia| inertia.samples.saturating_add(1))
                                        .unwrap_or(1),
                                    travel: previous.map(|inertia| inertia.travel).unwrap_or(0.0)
                                        + moved.x.hypot(moved.y),
                                    last_input: now,
                                    last_tick: now,
                                    max_x: scroll_hit.max_x,
                                    max_y: scroll_hit.max_y,
                                },
                            );
                        }
                        if offset_changed {
                            self.invalidate_scroll(
                                ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS,
                            );
                            self.dirty = true;
                        }
                    }
                }
            }
            ComponentInput::GestureSwipeBegin { fingers } => {
                return self.dispatch_swipe_begin(tree, fingers);
            }
            ComponentInput::GestureSwipeUpdate { dx, dy } => {
                return self.dispatch_swipe_update(tree, dx, dy);
            }
            ComponentInput::GestureSwipeEnd { cancelled } => {
                return self.dispatch_swipe_end(tree, cancelled);
            }
            ComponentInput::GesturePinchBegin { fingers } => {
                return self.dispatch_pinch_begin(tree, fingers);
            }
            ComponentInput::GesturePinchUpdate {
                dx,
                dy,
                scale,
                rotation,
            } => {
                return self.dispatch_pinch_update(tree, dx, dy, scale, rotation);
            }
            ComponentInput::GesturePinchEnd { cancelled } => {
                return self.dispatch_pinch_end(tree, cancelled);
            }
            ComponentInput::GestureHoldBegin { fingers } => {
                return self.dispatch_hold_begin(tree, fingers);
            }
            ComponentInput::GestureHoldEnd { cancelled } => {
                return self.dispatch_hold_end(tree, cancelled);
            }
            ComponentInput::TouchDown { id, x, y } => {
                return self.dispatch_touch_down(tree, id, x, y);
            }
            ComponentInput::TouchMove { id, x, y } => {
                return self.dispatch_touch_move(tree, id, x, y);
            }
            ComponentInput::TouchUp { id } => {
                return self.dispatch_touch_up(tree, id);
            }
            ComponentInput::TouchCancel => {
                return self.dispatch_touch_cancel(tree);
            }
            ComponentInput::Char { ch } => {
                if let Some(focused_key) = self.focused_key.clone() {
                    let input_node = find_node_by_key(tree, &focused_key);
                    let accepts_char = input_node.is_some_and(|node| input_accepts_char(node, ch));
                    if is_editable_input_key(tree, &focused_key)
                        && accepts_char
                        && let Some(input_node) = input_node
                    {
                        self.clear_selection();
                        self.ensure_input_value_seeded(input_node);
                        let current = self.insert_input_text(input_node.id, &ch.to_string());
                        self.invalidate_text_state();
                        return self.dispatch_text_input_value_handlers(
                            tree,
                            &focused_key,
                            &current,
                        );
                    }
                }

                let keyboard_settings = self.current_keyboard_settings();
                let key = ch.to_string();
                if let Some(requests) = self.dispatch_surface_shortcut(
                    tree,
                    &key,
                    KeyModifiers::default(),
                    &keyboard_settings,
                )? {
                    return Ok(requests);
                }
            }
            ComponentInput::TextInput { text } => {
                if text.is_empty() {
                    return Ok(Vec::new());
                }
                if let Some(focused_key) = self.focused_key.clone() {
                    let input_node = find_node_by_key(tree, &focused_key);
                    if is_editable_input_key(tree, &focused_key)
                        && let Some(input_node) = input_node
                    {
                        let accepted: String = text
                            .chars()
                            .filter(|ch| input_accepts_char(input_node, *ch))
                            .collect();
                        if !accepted.is_empty() {
                            self.clear_selection();
                            self.ensure_input_value_seeded(input_node);
                            let current = self.insert_input_text(input_node.id, &accepted);
                            self.invalidate_text_state();
                            return self.dispatch_text_input_value_handlers(
                                tree,
                                &focused_key,
                                &current,
                            );
                        }
                    }
                }

                // Key bindings are driven by key events. Preserve the old
                // single-character shortcut behavior for backends that only
                // provide a committed text event, but never interpret a
                // multi-character composition as several shortcuts.
                let mut chars = text.chars();
                if let (Some(ch), None) = (chars.next(), chars.next()) {
                    let keyboard_settings = self.current_keyboard_settings();
                    if let Some(requests) = self.dispatch_surface_shortcut(
                        tree,
                        &ch.to_string(),
                        KeyModifiers::default(),
                        &keyboard_settings,
                    )? {
                        return Ok(requests);
                    }
                }
            }
            ComponentInput::TextDelete {
                before_bytes,
                after_bytes,
            } => {
                if let Some(focused_key) = self.focused_key.clone() {
                    let input_node = find_node_by_key(tree, &focused_key);
                    if is_editable_input_key(tree, &focused_key)
                        && let Some(input_node) = input_node
                    {
                        self.ensure_input_value_seeded(input_node);
                        let previous = self
                            .input_values
                            .get(&input_node.id)
                            .cloned()
                            .unwrap_or_default();
                        let current =
                            self.delete_input_text(input_node.id, before_bytes, after_bytes);
                        if current != previous {
                            self.clear_selection();
                            self.invalidate_text_state();
                            return self.dispatch_text_input_value_handlers(
                                tree,
                                &focused_key,
                                &current,
                            );
                        }
                    }
                }
            }
            ComponentInput::TextInputEdit {
                preedit_present,
                preedit,
                preedit_cursor_begin,
                preedit_cursor_end,
                commit,
                before_bytes,
                after_bytes,
            } => {
                if let Some(focused_key) = self.focused_key.clone() {
                    let input_node = find_node_by_key(tree, &focused_key);
                    if is_editable_input_key(tree, &focused_key)
                        && let Some(input_node) = input_node
                    {
                        self.ensure_input_value_seeded(input_node);
                        let previous = self
                            .input_values
                            .get(&input_node.id)
                            .cloned()
                            .unwrap_or_default();
                        self.delete_input_text(input_node.id, before_bytes, after_bytes);
                        if let Some(commit) = commit {
                            let accepted: String = commit
                                .chars()
                                .filter(|ch| input_accepts_char(input_node, *ch))
                                .collect();
                            if !accepted.is_empty() {
                                self.insert_input_text(input_node.id, &accepted);
                            }
                        }
                        let current = self
                            .input_values
                            .get(&input_node.id)
                            .cloned()
                            .unwrap_or_default();
                        let insert_at = self
                            .input_cursors
                            .get(&input_node.id)
                            .copied()
                            .filter(|cursor| {
                                *cursor <= current.len() && current.is_char_boundary(*cursor)
                            })
                            .unwrap_or(current.len());
                        let next_preedit = preedit_present
                            .then(|| preedit.filter(|text| !text.is_empty()))
                            .flatten()
                            .map(|text| TextPreeditState {
                                text,
                                cursor_begin: preedit_cursor_begin,
                                cursor_end: preedit_cursor_end,
                                insert_at,
                            });
                        let preedit_changed = match next_preedit.as_ref() {
                            Some(next) => self.input_preedits.get(&input_node.id) != Some(next),
                            None => self.input_preedits.contains_key(&input_node.id),
                        };
                        if let Some(next) = next_preedit {
                            self.input_preedits.insert(input_node.id, next);
                        } else {
                            self.input_preedits.remove(&input_node.id);
                        }
                        if preedit_changed || current != previous {
                            self.invalidate_text_state();
                        }
                        if current != previous {
                            self.clear_selection();
                            return self.dispatch_text_input_value_handlers(
                                tree,
                                &focused_key,
                                &current,
                            );
                        }
                    }
                }
            }
            ComponentInput::KeyPressed { key, modifiers } => {
                return self.handle_key_pressed(tree, key, modifiers);
            }
            ComponentInput::KeyReleased { key, modifiers } => {
                return self.handle_key_released(tree, key, modifiers);
            }
        }

        Ok(Vec::new())
    }

    /// Dispatch `pointerenter`/`pointerleave` (plus the `mouseenter`/`mouseleave`
    /// aliases) script handlers for the delta between the previously hovered
    /// node path and the new one: nodes only in `previous_path` get leave
    /// handlers, nodes only in `new_path` get enter handlers. The event payload
    /// mirrors a click event so handlers can read `event.current_target.position`
    /// to position popovers, exactly as the `onclick` open path does.
    fn dispatch_hover_transition_handlers(
        &mut self,
        tree: &WidgetNode,
        previous_path: &[String],
        new_path: &[String],
        x: f32,
        y: f32,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let mut requests = Vec::new();
        let (left_keys, entered_keys) = hover_path_suffixes(previous_path, new_path);
        if left_keys.is_empty() && entered_keys.is_empty() {
            return Ok(requests);
        }
        let target_keys: HashSet<&str> = left_keys
            .iter()
            .chain(entered_keys.iter())
            .map(String::as_str)
            .collect();
        let nodes = mesh_core_interaction::find_nodes_on_paths(
            tree,
            &[previous_path, new_path],
            &target_keys,
        );

        for key in left_keys {
            let Some((node, bounds)) = nodes.get(key.as_str()) else {
                continue;
            };
            let has_pointerleave = node.event_handlers.contains_key("pointerleave");
            let has_mouseleave = node.event_handlers.contains_key("mouseleave");
            if !has_pointerleave && !has_mouseleave {
                continue;
            }
            let event = self.build_click_event_for(tree, key, Some(node), *bounds, x, y);
            let args = std::slice::from_ref(&event);
            if has_pointerleave {
                requests.extend(self.call_resolved_node_handler(node, "pointerleave", args)?);
            }
            if has_mouseleave {
                requests.extend(self.call_resolved_node_handler(node, "mouseleave", args)?);
            }
        }
        for key in entered_keys {
            let Some((node, bounds)) = nodes.get(key.as_str()) else {
                continue;
            };
            let has_pointerenter = node.event_handlers.contains_key("pointerenter");
            let has_mouseenter = node.event_handlers.contains_key("mouseenter");
            if !has_pointerenter && !has_mouseenter {
                continue;
            }
            let event = self.build_click_event_for(tree, key, Some(node), *bounds, x, y);
            let args = std::slice::from_ref(&event);
            if has_pointerenter {
                requests.extend(self.call_resolved_node_handler(node, "pointerenter", args)?);
            }
            if has_mouseenter {
                requests.extend(self.call_resolved_node_handler(node, "mouseenter", args)?);
            }
        }
        Ok(requests)
    }
}

/// Stands for one character of a secret the shell holds.
const SECRET_PLACEHOLDER: char = '•';

fn is_password_field(node: &WidgetNode) -> bool {
    node.tag == "input"
        && node
            .attributes
            .get(mesh_core_elements::Prop::Type)
            .is_some_and(|value| value == "password")
}

fn first_password_field(node: &WidgetNode) -> Option<&WidgetNode> {
    if is_password_field(node) {
        return Some(node);
    }
    node.children.iter().find_map(first_password_field)
}

pub(super) fn is_bare_printable_key(key: &str, modifiers: KeyModifiers) -> bool {
    !modifiers.ctrl
        && !modifiers.alt
        && key.chars().count() == 1
        && key.chars().all(|ch| !ch.is_control())
}

#[cfg(test)]
mod press_target_tests {
    use super::hover_path_suffixes;
    use super::pointer_event_target_with_focus;
    use super::widgets::captured_release_key;
    use mesh_core_elements::WidgetNode;
    use mesh_core_interaction::find_focusable_at;

    fn positioned_node(key: &str, tag: &str, x: f32, y: f32, w: f32, h: f32) -> WidgetNode {
        let mut node = WidgetNode::new(tag);
        node.set_mesh_key(key);
        node.layout.x = x;
        node.layout.y = y;
        node.layout.width = w;
        node.layout.height = h;
        node
    }

    #[test]
    fn fused_lookup_matches_focusable_target_with_click_handler() {
        let mut button = positioned_node("root/0", "button", 0.0, 0.0, 40.0, 20.0);
        button
            .event_handlers
            .insert("click".into(), "onClick".into());
        let mut root = positioned_node("root", "row", 0.0, 0.0, 40.0, 20.0);
        root.children.push(button);

        let (target, focusable) = pointer_event_target_with_focus(&root, 10.0, 10.0);
        assert_eq!(target.as_deref(), Some("root/0"));
        assert_eq!(focusable.as_deref(), Some("root/0"));
        assert_eq!(focusable, find_focusable_at(&root, 10.0, 10.0));
    }

    #[test]
    fn fused_lookup_falls_back_to_click_handler_when_not_focusable() {
        let mut clickable = positioned_node("root/0", "box", 0.0, 0.0, 40.0, 20.0);
        clickable
            .event_handlers
            .insert("click".into(), "onClick".into());
        let mut root = positioned_node("root", "row", 0.0, 0.0, 40.0, 20.0);
        root.children.push(clickable);

        let (target, focusable) = pointer_event_target_with_focus(&root, 10.0, 10.0);
        assert_eq!(target.as_deref(), Some("root/0"));
        assert_eq!(focusable, None);
        assert_eq!(find_focusable_at(&root, 10.0, 10.0), None);
    }

    #[test]
    fn fused_lookup_returns_none_outside_any_target() {
        let mut clickable = positioned_node("root/0", "box", 0.0, 0.0, 40.0, 20.0);
        clickable
            .event_handlers
            .insert("click".into(), "onClick".into());
        let mut root = positioned_node("root", "row", 0.0, 0.0, 40.0, 20.0);
        root.children.push(clickable);

        let (target, focusable) = pointer_event_target_with_focus(&root, 500.0, 500.0);
        assert_eq!(target, None);
        assert_eq!(focusable, None);
    }

    #[test]
    fn captured_release_key_skips_hit_test_when_release_stays_inside_press_bounds() {
        let mut root = positioned_node("root", "row", 0.0, 0.0, 40.0, 20.0);
        let mut button = positioned_node("root/0", "button", 0.0, 0.0, 40.0, 20.0);
        button
            .event_handlers
            .insert("click".into(), "onClick".into());
        root.children.push(button);

        let captured = captured_release_key(
            &root,
            Some("root/0"),
            Some((0.0, 0.0, 40.0, 20.0)),
            39.0,
            19.0,
        );

        assert_eq!(captured.as_deref(), Some("root/0"));
    }

    #[test]
    fn captured_release_key_falls_back_to_hit_test_outside_press_bounds() {
        let mut root = positioned_node("root", "row", 0.0, 0.0, 80.0, 20.0);
        let mut button = positioned_node("root/0", "button", 0.0, 0.0, 40.0, 20.0);
        button
            .event_handlers
            .insert("click".into(), "onClick".into());
        root.children.push(button);

        let captured = captured_release_key(
            &root,
            Some("root/0"),
            Some((0.0, 0.0, 10.0, 10.0)),
            20.0,
            10.0,
        );

        assert_eq!(captured.as_deref(), Some("root/0"));
    }

    #[test]
    fn captured_release_key_rejects_different_release_target() {
        let mut root = positioned_node("root", "row", 0.0, 0.0, 80.0, 20.0);
        let mut left = positioned_node("root/0", "button", 0.0, 0.0, 40.0, 20.0);
        left.event_handlers.insert("click".into(), "onLeft".into());
        let mut right = positioned_node("root/1", "button", 40.0, 0.0, 40.0, 20.0);
        right
            .event_handlers
            .insert("click".into(), "onRight".into());
        root.children.push(left);
        root.children.push(right);

        let captured = captured_release_key(
            &root,
            Some("root/0"),
            Some((0.0, 0.0, 10.0, 10.0)),
            60.0,
            10.0,
        );

        assert_eq!(captured, None);
    }

    #[test]
    fn hover_path_suffixes_preserve_transition_order() {
        let previous = ["root", "panel", "left", "button"]
            .map(str::to_owned)
            .to_vec();
        let new = ["root", "panel", "right", "label"]
            .map(str::to_owned)
            .to_vec();

        let (left, entered) = hover_path_suffixes(&previous, &new);

        assert_eq!(left, ["left", "button"]);
        assert_eq!(entered, ["right", "label"]);
    }
}

pub(in crate::component) use keyboard::annotate_node_by_keybind;

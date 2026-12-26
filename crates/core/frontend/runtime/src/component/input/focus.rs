use super::super::*;
use mesh_core_elements::style::{Overflow, TextAlign, TextDirection, TextOverflow};
use mesh_core_elements::{Prop, TextMeasureContext, TextMeasureRevisions};

/// How long a keyboard reveal keeps following the focused control's focus
/// transitions; it stops there so an endless animation cannot pin the scroll.
const FOCUS_REVEAL_SETTLE: std::time::Duration = std::time::Duration::from_millis(500);

/// A keyboard-focused control to scroll into view again once the frame that
/// styles its focus ring has painted.
#[derive(Debug)]
pub(in crate::component) struct FocusReveal {
    key: String,
    started: std::time::Instant,
    awaiting_frame: bool,
}

impl FrontendSurfaceComponent {
    pub(in crate::component) fn set_focus_target(
        &mut self,
        tree: &WidgetNode,
        next_key: Option<String>,
        focus_visible: bool,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let next_key = if let Some(scope) = mesh_core_interaction::active_modal_scope(tree) {
            next_key
                .filter(|key| mesh_core_interaction::scope_contains(scope, key))
                .or_else(|| collect_focus_traversal(tree).into_iter().next())
                .or_else(|| scope.mesh_key().map(str::to_owned))
        } else {
            next_key
        };
        let next_key = next_key
            .filter(|key| node_can_receive_interaction(tree, key, InteractionTarget::Focus));

        let next_id = next_key
            .as_deref()
            .and_then(|key| find_node_by_key(tree, key).map(|node| node.id));
        let mut transaction = self.interaction_state.begin();
        transaction.focus(next_id, focus_visible);
        self.commit_interaction_delta(transaction);

        self.apply_focus_target_after_transaction(tree, next_key, focus_visible)
    }

    pub(super) fn apply_focus_target_after_transaction(
        &mut self,
        tree: &WidgetNode,
        next_key: Option<String>,
        focus_visible: bool,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        self.unshown_auto_focus = None;
        let previous_key = self.focused_key.clone();
        let mut requests = Vec::new();
        if previous_key != next_key {
            self.keyboard_button_press_activations.clear();
            self.input_preedits.clear();
            self.clear_input_selection_anchors();
            if let Some(previous_key) = previous_key.as_deref() {
                let event = self.build_focus_event(tree, previous_key, "blur");
                requests.extend(self.call_node_handler(tree, previous_key, "blur", &[event])?);
                requests.extend(self.combobox_blurred(tree, previous_key)?);
            }
            self.focused_key = next_key.clone();
            self.focused_id = next_key
                .as_deref()
                .and_then(|key| find_node_by_key(tree, key).map(|node| node.id));
            if let Some(next_key) = next_key.as_deref() {
                let event = self.build_focus_event(tree, next_key, "focus");
                requests.extend(self.call_node_handler(tree, next_key, "focus", &[event])?);
            }
        }

        self.focus_visible_key = if focus_visible { next_key } else { None };
        self.focus_visible_id = if focus_visible { self.focused_id } else { None };
        Ok(requests)
    }

    /// Tab onto a control that auto focus seeded without a ring shows that
    /// control instead of moving past it, as a first Tab with nothing focused
    /// would. An editable field is excluded: its caret already shows focus.
    pub(super) fn reveal_unshown_auto_focus(&mut self, tree: &WidgetNode, backward: bool) -> bool {
        let Some(key) = self.unshown_auto_focus.take() else {
            return false;
        };
        if backward
            || self.focus_visible_key.is_some()
            || self.focused_key.as_deref() != Some(key.as_str())
            || is_editable_input_key(tree, &key)
            || !node_can_receive_interaction(tree, &key, InteractionTarget::Focus)
        {
            return false;
        }
        let mut transaction = self.interaction_state.begin();
        transaction.focus(self.focused_id, true);
        self.commit_interaction_delta(transaction);
        self.focus_visible_key = Some(key.clone());
        self.focus_visible_id = self.focused_id;
        self.reveal_keyboard_focus(tree, &key);
        true
    }

    pub(super) fn advance_keyboard_focus(
        &mut self,
        tree: &WidgetNode,
        backward: bool,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        // The parent surface's clip can exclude an entire promoted popup.
        // Traverse its own content first, retaining normal Tab at the edges.
        let current = self.focused_key.as_deref();
        let next_key = current
            .and_then(|key| self.disclosures.adjacent_tab_stop(tree, key, backward))
            .or_else(|| next_focus_target(tree, current, backward));
        self.focus_tab_stop(tree, next_key)
    }

    pub(super) fn focus_tab_stop(
        &mut self,
        tree: &WidgetNode,
        next_key: Option<String>,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let requests = self.set_focus_target(tree, next_key, true)?;
        if let Some(key) = self.focused_key.clone() {
            self.reveal_keyboard_focus(tree, &key);
        }
        Ok(requests)
    }

    /// Scroll each scrollable ancestor just enough to show a control that
    /// keyboard traversal reached outside its viewport, with its focus ring.
    pub(in crate::component) fn reveal_keyboard_focus(&mut self, tree: &WidgetNode, key: &str) {
        self.scroll_focus_into_view(tree, key);
        self.focus_reveal_after_frame = Some(FocusReveal {
            key: key.to_owned(),
            started: mesh_core_scripting::clock::now(),
            awaiting_frame: true,
        });
    }

    pub(super) fn scroll_focus_into_view(&mut self, tree: &WidgetNode, key: &str) {
        let options = serde_json::json!({ "smooth": true, "duration": 160 });
        let mut moved = false;
        // The parent surface can clip the entire child popup.
        let root = self.disclosures.open_popup_for(tree, key).unwrap_or(tree);
        // Measure from where running scroll animations will settle, so a
        // later reveal neither restarts nor cancels one already on its way.
        let mut settled = self.scroll_offsets.clone();
        settled.extend(
            self.scroll_animations
                .iter()
                .map(|(container, animation)| (*container, animation.target)),
        );
        for (container, target) in scroll_into_view_offsets(root, key, &settled) {
            let current = self
                .scroll_offsets
                .get(&container)
                .copied()
                .unwrap_or_default();
            moved |= self.apply_scroll_target(container, current, target, &options);
        }
        if moved {
            self.invalidate(ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS);
        }
    }

    pub(in crate::component) fn focus_reveal_frame_painted(&mut self) {
        if let Some(reveal) = self.focus_reveal_after_frame.as_mut() {
            reveal.awaiting_frame = false;
        }
    }

    pub(in crate::component) fn focus_reveal_due(&self) -> bool {
        self.focus_reveal_after_frame
            .as_ref()
            .is_some_and(|reveal| !reveal.awaiting_frame)
    }

    /// Repeat the reveal against the painted tree, whose focused control now
    /// carries its focus-visible outline, and again after each frame while
    /// its focus transitions (a hover scale, say) are still growing it.
    pub(in crate::component) fn settle_focus_reveal(&mut self, now: std::time::Instant) {
        if !self.focus_reveal_due() {
            return;
        }
        let Some(mut reveal) = self.focus_reveal_after_frame.take() else {
            return;
        };
        if self.focused_key.as_deref() != Some(reveal.key.as_str()) {
            return;
        }
        if let Some(tree) = self.last_tree.take() {
            self.scroll_focus_into_view(&tree, &reveal.key);
            self.last_tree = Some(tree);
        }
        if self.transitions.has_active(now)
            && now.saturating_duration_since(reveal.started) < FOCUS_REVEAL_SETTLE
        {
            reveal.awaiting_frame = true;
            self.focus_reveal_after_frame = Some(reveal);
        }
    }

    pub(super) fn pointer_focus_visible_for_key(&self, tree: &WidgetNode, key: &str) -> bool {
        // A click shows the ring only where the next step is keyboard work:
        // typing into an input, or arrow keys on a slider. Controls a click
        // has already operated (buttons, tabs, options, checkboxes, list and
        // menu items) stay ringless, as in browsers; any key pressed on them
        // afterwards lights the ring.
        find_node_by_key(tree, key)
            .is_some_and(|node| matches!(node.tag.as_str(), "input" | "slider"))
    }

    /// Tab handling that knows about cross-surface focus transfer:
    /// - If the focused element declares `popover_target="X"` and X is a
    ///   visible surface, forward Tab transfers focus into X's first
    ///   tabbable and records the trigger as the return target. Shift+Tab
    ///   stays in-surface (you Tab *out* via end-of-chain wrap, not by
    ///   shifting back from the trigger).
    /// - If this surface has a `return_focus` set (it was entered via
    ///   transfer) and the in-surface Tab would wrap around, transfer
    ///   focus back to the return target instead and close this surface.
    /// - Otherwise: ordinary in-surface advance.
    pub(super) fn handle_tab_with_cross_surface(
        &mut self,
        tree: &WidgetNode,
        backward: bool,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        // A click grab owns the keyboard until dismissal, even when the host
        // has its own return target or clips the entire child surface.
        if let Some(key) = self.focused_key.as_deref()
            && let Some(popup) = self.disclosures.open_popup_for(tree, key)
            && PopoverPlacement::from_node(popup)
                .is_ok_and(|placement| placement.grab == mesh_core_elements::PopoverGrab::Click)
        {
            let next = next_focus_target(popup, Some(key), backward);
            return self.focus_tab_stop(tree, next);
        }
        if mesh_core_interaction::active_modal_scope(tree).is_some() {
            return self.advance_keyboard_focus(tree, backward);
        }
        let current = self.focused_key.clone();
        let traversal =
            mesh_core_interaction::collect_focus_traversal_from(tree, current.as_deref());

        // Forward Tab on a key that triggered an open popover → transfer
        // into that popover. The mapping is registered when the click
        // handler called `mesh.popover.activate(...)`; normally activation
        // focuses immediately, but this still supports focus=false.
        if !backward {
            if let Some(focused) = current.as_deref() {
                if let Some(target) = self.triggered_popovers.get(focused).cloned() {
                    return Ok(vec![CoreRequest::TransferTabFocus {
                        from_surface: self.surface_id().to_string(),
                        to_surface: target,
                        target: TabFocusTarget::First,
                        return_target: Some((self.surface_id().to_string(), focused.to_string())),
                        target_closes_on_leave: true,
                        close_source: None,
                    }]);
                }
            }
        }

        // End-of-chain wrap inside a popover with a return target → transfer back + close.
        if let Some(return_focus) = self.return_focus.clone() {
            if !traversal.is_empty() {
                let at_boundary = match (current.as_deref(), backward) {
                    (Some(key), false) => traversal.last().map(String::as_str) == Some(key),
                    (Some(key), true) => traversal.first().map(String::as_str) == Some(key),
                    (None, _) => false,
                };
                if at_boundary {
                    let (return_surface, return_key) = return_focus;
                    let target = if backward {
                        // Shift+Tab leaves a popover by landing on the
                        // trigger itself, so the user can shift+tab
                        // again to keep going backward through the
                        // navbar. Forward Tab skips past the trigger.
                        TabFocusTarget::AtKey(return_key)
                    } else {
                        TabFocusTarget::AfterKey(return_key)
                    };
                    let close = if self.close_on_focus_leave {
                        Some(self.surface_id().to_string())
                    } else {
                        None
                    };
                    return Ok(vec![CoreRequest::TransferTabFocus {
                        from_surface: self.surface_id().to_string(),
                        to_surface: return_surface,
                        target,
                        return_target: None,
                        target_closes_on_leave: false,
                        close_source: close,
                    }]);
                }
            }
        }

        self.advance_keyboard_focus(tree, backward)
    }

    /// Apply a focus transfer received from the shell (cross-surface Tab).
    /// `target` selects which key in this surface receives focus; the
    /// `return_focus`/`close_on_focus_leave` flags govern what happens on
    /// the next Tab/Shift+Tab leave. Called from the shell's
    /// `TransferTabFocus` request handler. The component must already have
    /// painted at least once (otherwise tree traversal is empty); for
    /// freshly-shown surfaces, the shell pairs this with a paint pass.
    pub(in crate::component) fn apply_focus_transfer_from_traversal(
        &mut self,
        traversal: &[String],
        target: &super::super::TabFocusTarget,
        return_focus: Option<(String, String)>,
        close_on_focus_leave: bool,
    ) {
        let new_key = match target {
            super::super::TabFocusTarget::First => traversal.first().cloned(),
            super::super::TabFocusTarget::Last => traversal.last().cloned(),
            super::super::TabFocusTarget::AfterKey(anchor) => {
                let pos = traversal.iter().position(|k| k == anchor);
                match pos {
                    // Wrap to first if anchor was the last entry.
                    Some(i) if i + 1 < traversal.len() => Some(traversal[i + 1].clone()),
                    Some(_) => traversal.first().cloned(),
                    None => traversal.first().cloned(),
                }
            }
            super::super::TabFocusTarget::AtKey(anchor) => {
                if traversal.iter().any(|k| k == anchor) {
                    Some(anchor.clone())
                } else {
                    traversal.first().cloned()
                }
            }
        };
        if let Some(key) = new_key {
            self.input_preedits.clear();
            let node_id = Some(runtime_node_id_for_key(&key));
            let mut transaction = self.interaction_state.begin();
            transaction.focus(node_id, true);
            self.commit_interaction_delta(transaction);
            self.focused_key = Some(key.clone());
            self.focus_visible_key = Some(key);
            self.focused_id = self.focused_key.as_deref().map(runtime_node_id_for_key);
            self.focus_visible_id = self.focused_id;
            self.invalidate_interaction_restyle();
        }
        self.return_focus = return_focus;
        self.close_on_focus_leave = close_on_focus_leave;
    }

    /// Clear focus state on a surface that just lost focus to another
    /// surface. Called from the shell's `TransferTabFocus` handler on the
    /// source side.
    pub(in crate::component) fn clear_focus_for_transfer(&mut self) {
        self.input_preedits.clear();
        let mut transaction = self.interaction_state.begin();
        transaction.focus(None, false);
        self.commit_interaction_delta(transaction);
        self.focused_key = None;
        self.focus_visible_key = None;
        self.focused_id = None;
        self.focus_visible_id = None;
        self.invalidate_interaction_restyle();
    }

    /// Escape inside a surface with a recorded `return_focus` (i.e. a
    /// popover entered via Tab from another surface) closes the popover
    /// and lands focus back on the trigger element. Returns `Ok(None)` for
    /// surfaces that aren't popovers — the caller falls back to whatever
    /// the script-defined Escape handler does.
    pub(super) fn handle_escape_with_cross_surface(
        &mut self,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        let Some((return_surface, return_key)) = self.return_focus.clone() else {
            return Ok(None);
        };
        let close = if self.close_on_focus_leave {
            Some(self.surface_id().to_string())
        } else {
            None
        };
        Ok(Some(vec![CoreRequest::TransferTabFocus {
            from_surface: self.surface_id().to_string(),
            to_surface: return_surface,
            target: TabFocusTarget::AtKey(return_key),
            return_target: None,
            target_closes_on_leave: false,
            close_source: close,
        }]))
    }

    /// If `pending_auto_focus` is set (the surface just became visible), seed
    /// `focused_key` with its initial focus target so keyboard works
    /// immediately, with no need to click into the surface first. No-op if
    /// nothing is focusable or if focus was already established (e.g. the
    /// user clicked something in the same paint frame).
    pub(in crate::component) fn apply_pending_auto_focus(&mut self, tree: &WidgetNode) {
        if !self.pending_auto_focus {
            return;
        }
        self.pending_auto_focus = false;
        if self.focused_key.is_some() {
            return;
        }
        // Focus without a ring: a surface shown by a pointer click or at
        // startup must not paint one. The first key press makes it visible,
        // and keyboard-driven entry (Tab transfer) sets visibility itself.
        let scope = mesh_core_interaction::active_modal_scope(tree).unwrap_or(tree);
        if let Some(first) = mesh_core_interaction::initial_focus_target(tree, scope) {
            self.input_preedits.clear();
            let node_id = find_node_by_key(tree, &first).map(|node| node.id);
            let mut transaction = self.interaction_state.begin();
            transaction.focus(node_id, false);
            self.commit_interaction_delta(transaction);
            self.unshown_auto_focus = Some(first.clone());
            self.focused_key = Some(first);
            self.focus_visible_key = None;
            self.focused_id = self.focused_key.as_deref().map(runtime_node_id_for_key);
            self.focus_visible_id = None;
        }
    }

    pub(super) fn normalized_focused_key(&mut self, tree: &WidgetNode) -> Option<String> {
        let focused_key = self.focused_key.clone()?;
        if node_can_receive_interaction(tree, &focused_key, InteractionTarget::Focus) {
            Some(focused_key)
        } else {
            self.input_preedits.clear();
            let mut transaction = self.interaction_state.begin();
            transaction.focus(None, false);
            self.commit_interaction_delta(transaction);
            self.focused_key = None;
            self.focus_visible_key = None;
            self.focused_id = None;
            self.focus_visible_id = None;
            None
        }
    }

    pub(super) fn selection_copy_payload(&self, tree: &WidgetNode) -> Option<String> {
        let selection = self.selection.as_ref()?;
        let node = find_node_by_key(tree, &selection.anchor.node_key)?;
        if node.tag != "text" {
            return None;
        }

        let text = node
            .attributes
            .get(Prop::Text)
            .map(String::as_str)
            .or_else(|| node.attributes.get(Prop::Content).map(String::as_str))
            .unwrap_or("");
        if text.is_empty() {
            return None;
        }

        let style = &node.computed_style;
        if style.text_overflow == TextOverflow::Ellipsis
            || style.line_clamp.is_some()
            || style.overflow_x != Overflow::Visible
            || style.overflow_y != Overflow::Visible
        {
            return None;
        }

        let inset = style.padding.plus(style.border_width);
        let inner_width = (node.layout.width - inset.horizontal()).max(0.0);
        if inner_width <= 0.0 {
            return None;
        }

        let text_align =
            if style.text_direction == TextDirection::Rtl && style.text_align == TextAlign::Left {
                TextAlign::Right
            } else {
                style.text_align
            };
        let text_x = node.layout.x + inset.left;
        let text_y = node.layout.y + inset.top;
        let text = node.shaped_text(text);
        let geometry = SharedTextMeasurer.selection_geometry_in_context(
            &TextMeasureContext {
                text: &text,
                font_family: &style.font_family,
                font_size: style.used_font_size(),
                font_weight: style.font_weight,
                font_style: style.font_style,
                letter_spacing: style.letter_spacing,
                line_height: style.used_line_height(),
                text_direction: style.text_direction,
                white_space: style.white_space,
                max_lines: None,
                language: node.attributes.get(Prop::Lang).map_or("", String::as_str),
                shaping_features: node.shaping_features(),
                max_width: Some(inner_width),
                revisions: TextMeasureRevisions::default(),
            },
            text_align,
            (selection.anchor.x - text_x, selection.anchor.y - text_y),
            (selection.focus.x - text_x, selection.focus.y - text_y),
        )?;

        if geometry.selected_text.is_empty() {
            return None;
        }

        Some(geometry.selected_text)
    }
}

/// Selectable-text press target at a point, or `None` if the point is over
/// an interactive element (buttons, inputs, menu items, anything with a
/// click handler, ...) or not over selectable text at all.
///
/// `find_node_path_at` returns a depth-many key path; resolving each key with
/// a separate `find_node_by_key` call re-walks the whole tree per key
/// (O(depth × tree)). `find_nodes_by_keys` resolves the whole path in one
/// traversal instead.
pub(super) fn selectable_text_target_key(tree: &WidgetNode, x: f32, y: f32) -> Option<String> {
    let path = find_node_path_at(tree, x, y)?;
    let keys: std::collections::HashSet<&str> = path.iter().map(String::as_str).collect();
    let nodes = find_nodes_by_keys(tree, &keys);

    let is_interactive = path.iter().any(|key| {
        nodes.get(key.as_str()).is_some_and(|(node, _)| {
            matches!(node.tag.as_str(), "button" | "slider" | "input")
                || node_is_source(
                    node,
                    &[
                        "select",
                        "option",
                        "switch",
                        "checkbox",
                        "radio",
                        "menu",
                        "menu-item",
                        "command-item",
                        "preference-row",
                        "tab",
                        "list-item",
                    ],
                )
                || node.event_handlers.contains_key("click")
        })
    });
    if is_interactive {
        return None;
    }

    path.into_iter().rev().find(|key| {
        nodes.get(key.as_str()).is_some_and(|(node, _)| {
            node.tag == "text"
                && mesh_core_elements::ShapePath::for_text(node).is_none()
                && node
                    .attributes
                    .get(Prop::Selectable)
                    .is_some_and(|value| matches!(value.as_str(), "" | "true" | "1"))
        })
    })
}

#[cfg(test)]
mod selectable_text_target_key_tests {
    use super::*;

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
    fn finds_selectable_text_with_no_interactive_ancestors() {
        let mut text = positioned_node("root/0", "text", 0.0, 0.0, 40.0, 20.0);
        text.attributes.insert(Prop::Selectable, "true".into());
        let mut root = positioned_node("root", "row", 0.0, 0.0, 40.0, 20.0);
        root.children.push(text);

        assert_eq!(
            selectable_text_target_key(&root, 10.0, 10.0).as_deref(),
            Some("root/0")
        );
    }

    #[test]
    fn returns_none_when_an_ancestor_is_interactive() {
        let mut text = positioned_node("root/0/0", "text", 0.0, 0.0, 40.0, 20.0);
        text.attributes.insert(Prop::Selectable, "true".into());
        let mut button = positioned_node("root/0", "button", 0.0, 0.0, 40.0, 20.0);
        button.children.push(text);
        let mut root = positioned_node("root", "row", 0.0, 0.0, 40.0, 20.0);
        root.children.push(button);

        assert_eq!(selectable_text_target_key(&root, 10.0, 10.0), None);
    }

    #[test]
    fn returns_none_for_non_selectable_text() {
        let text = positioned_node("root/0", "text", 0.0, 0.0, 40.0, 20.0);
        let mut root = positioned_node("root", "row", 0.0, 0.0, 40.0, 20.0);
        root.children.push(text);

        assert_eq!(selectable_text_target_key(&root, 10.0, 10.0), None);
    }

    fn chain_leaf(depth: usize) -> WidgetNode {
        if depth == 0 {
            let mut text = positioned_node("chain/leaf", "text", 0.0, 0.0, 40.0, 20.0);
            text.attributes.insert(Prop::Selectable, "true".into());
            text
        } else {
            let mut node = positioned_node(&format!("chain/{depth}"), "box", 0.0, 0.0, 40.0, 20.0);
            node.children.push(chain_leaf(depth - 1));
            node
        }
    }

    // A deep single-child chain (models path length) plus wide unrelated
    // padding subtrees off the root (models total tree size), so a
    // per-path-key `find_node_by_key` walk pays for the whole tree on every
    // one of the `depth` keys.
    fn chain_tree_with_padding(depth: usize, padding: usize) -> WidgetNode {
        let mut root = positioned_node("root", "column", 0.0, 0.0, 40.0, 20.0);
        for index in 0..padding {
            root.children.push(positioned_node(
                &format!("pad/{index}"),
                "box",
                1000.0,
                1000.0,
                10.0,
                10.0,
            ));
        }
        root.children.push(chain_leaf(depth));
        root
    }

    fn old_selectable_text_target_key(tree: &WidgetNode, x: f32, y: f32) -> Option<String> {
        let path = find_node_path_at(tree, x, y)?;
        if path.iter().any(|key| {
            find_node_by_key(tree, key).is_some_and(|node| {
                matches!(node.tag.as_str(), "button" | "slider" | "input")
                    || node_is_source(
                        node,
                        &[
                            "select",
                            "option",
                            "switch",
                            "checkbox",
                            "radio",
                            "menu",
                            "menu-item",
                            "command-item",
                            "preference-row",
                            "tab",
                            "list-item",
                        ],
                    )
                    || node.event_handlers.contains_key("click")
            })
        }) {
            return None;
        }

        path.into_iter().rev().find(|key| {
            find_node_by_key(tree, key).is_some_and(|node| {
                node.tag == "text"
                    && node
                        .attributes
                        .get(Prop::Selectable)
                        .is_some_and(|value| matches!(value.as_str(), "" | "true" | "1"))
            })
        })
    }

    #[test]
    fn fused_lookup_matches_old_per_key_walk_on_deep_chain() {
        let tree = chain_tree_with_padding(40, 200);
        assert_eq!(
            selectable_text_target_key(&tree, 10.0, 10.0),
            old_selectable_text_target_key(&tree, 10.0, 10.0)
        );
        assert_eq!(
            selectable_text_target_key(&tree, 10.0, 10.0).as_deref(),
            Some("chain/leaf")
        );
    }
}

use super::super::*;
use mesh_core_elements::Prop;
use mesh_core_wayland::WHEEL_AXIS_UNITS_PER_DETENT;

#[derive(Debug, Clone, PartialEq)]
pub(in crate::component) struct PressedTargetSnapshot {
    pub(super) key: String,
    pub(super) bounds: (f32, f32, f32, f32),
    pub(super) tag: String,
    pub(super) current_target: serde_json::Value,
    pub(super) activation_item: bool,
    pub(super) click_handler: Option<PressedHandlerSnapshot>,
    activate_handler: Option<PressedHandlerSnapshot>,
    /// A `pointermove` handler has run for this press: the pointer drives
    /// geometry directly until release.
    pub(in crate::component) dragged: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct PressedHandlerSnapshot {
    handler: HandlerTarget,
    args: Vec<serde_json::Value>,
}

impl PressedHandlerSnapshot {
    pub(super) fn from_node(node: &WidgetNode, event_name: &str) -> Option<Self> {
        if let Some(call) = node.event_handler_calls.get(event_name) {
            return Some(Self {
                handler: call.handler.clone(),
                args: call.args.clone(),
            });
        }
        node.event_handlers.get(event_name).map(|handler| Self {
            handler: handler.clone(),
            args: Vec::new(),
        })
    }
}

impl PressedTargetSnapshot {
    pub(super) fn from_node(key: &str, node: &WidgetNode, bounds: (f32, f32, f32, f32)) -> Self {
        let (left, top, right, bottom) = bounds;
        let width = (right - left).max(0.0);
        let height = (bottom - top).max(0.0);
        let bounds_json = serde_json::json!({
            "left": left,
            "top": top,
            "right": right,
            "bottom": bottom,
            "width": width,
            "height": height,
        });
        let position = serde_json::json!({
            "margin_left": left.round() as i32,
            "margin_bottom": bottom.round() as i32,
            "width": width.round() as i32,
            "height": height.round() as i32,
        });
        let mut current_target =
            element_snapshot_json(node, left - node.layout.x, top - node.layout.y);
        if let Some(object) = current_target.as_object_mut() {
            object.insert("key".into(), serde_json::Value::String(key.to_string()));
            object.insert("tag".into(), serde_json::Value::String(node.tag.clone()));
            object.insert("bounds".into(), bounds_json);
            object.insert("position".into(), position);
        }
        Self {
            key: key.to_string(),
            bounds,
            tag: node.tag.clone(),
            current_target,
            activation_item: node_is_source(
                node,
                &[
                    "menu-item",
                    "command-item",
                    "preference-row",
                    "tab",
                    "list-item",
                ],
            ),
            click_handler: PressedHandlerSnapshot::from_node(node, "click"),
            activate_handler: PressedHandlerSnapshot::from_node(node, "activate"),
            dragged: false,
        }
    }
}

fn add_event_fields(mut event: serde_json::Value, fields: serde_json::Value) -> serde_json::Value {
    let Some(object) = event.as_object_mut() else {
        return event;
    };
    if let serde_json::Value::Object(fields) = fields {
        object.extend(fields);
    }
    event
}

fn dominant_direction(dx: f32, dy: f32) -> Option<&'static str> {
    if dx.abs() <= f32::EPSILON && dy.abs() <= f32::EPSILON {
        return None;
    }
    if dx.abs() >= dy.abs() {
        Some(if dx < 0.0 { "left" } else { "right" })
    } else if dy < 0.0 {
        Some("up")
    } else {
        Some("down")
    }
}

pub(in crate::component) const LONG_PRESS_DELAY: Duration = Duration::from_millis(500);
const TAP_MAX_DURATION: Duration = LONG_PRESS_DELAY;
const DOUBLE_TAP_DELAY: Duration = Duration::from_millis(350);
const TOUCH_SLOP: f32 = 12.0;

fn touch_target_key(tree: &WidgetNode, x: f32, y: f32) -> Option<String> {
    const TOUCH_EVENTS: [&str; 9] = [
        "touchstart",
        "touchmove",
        "touchend",
        "touchcancel",
        "tap",
        "doubletap",
        "longpress",
        "click",
        "activate",
    ];
    find_node_path_at(tree, x, y)?
        .into_iter()
        .rev()
        .find(|key| {
            find_node_by_key(tree, key).is_some_and(|node| {
                TOUCH_EVENTS
                    .iter()
                    .any(|event| node_has_handler(node, event))
                    || node_is_source(
                        node,
                        &[
                            "menu-item",
                            "command-item",
                            "preference-row",
                            "tab",
                            "list-item",
                        ],
                    )
            })
        })
}

fn touch_distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

fn node_has_handler(node: &WidgetNode, event_name: &str) -> bool {
    node.event_handlers.contains_key(event_name)
        || node.event_handler_calls.contains_key(event_name)
}

impl FrontendSurfaceComponent {
    pub(super) fn dispatch_captured_pointer_handler(
        &mut self,
        tree: &WidgetNode,
        name: &str,
        x: f32,
        y: f32,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(target) = self.pointer_down_target.clone() else {
            return Ok(Vec::new());
        };
        let Some(node) = find_node_by_key(tree, &target.key) else {
            return Ok(Vec::new());
        };
        if !node.event_handlers.contains_key(name) {
            return Ok(Vec::new());
        }
        if name == "pointermove"
            && let Some(pressed) = self.pointer_down_target.as_mut()
        {
            pressed.dragged = true;
        }
        let mut event = self.build_click_event_for_pressed_target_button(
            tree,
            &target,
            x,
            y,
            mesh_core_wayland::PRIMARY_POINTER_BUTTON,
        );
        event["type"] = serde_json::json!(name);
        self.call_resolved_node_handler(node, name, &[event])
    }

    /// Tell an input's handlers its text changed. A combobox field opens its
    /// popup first, so the handlers may close it again.
    pub(super) fn dispatch_text_input_value_handlers(
        &mut self,
        tree: &WidgetNode,
        input_key: &str,
        value: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let mut requests = self.combobox_text_edited(tree, input_key)?;
        requests.extend(self.dispatch_input_value_handlers(tree, input_key, value)?);
        Ok(requests)
    }

    fn dispatch_input_value_handlers(
        &mut self,
        tree: &WidgetNode,
        input_key: &str,
        value: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let payload = serde_json::json!(value);
        let args = std::slice::from_ref(&payload);
        let mut requests = self.call_node_handler(tree, input_key, "input", args)?;
        // `onchange` may already reset what `oninput` stored.
        self.record_accepted_input_value(tree, input_key, value);
        requests.extend(self.call_node_handler(tree, input_key, "change", args)?);
        self.record_accepted_input_value(tree, input_key, value);
        Ok(requests)
    }

    /// When the script stored the typed text in the state an input's `value`
    /// is bound to, record it as the input's last script value. A script that
    /// resets that state before the next paint then replaces the typed text:
    /// comparing painted values alone would miss the round trip.
    fn record_accepted_input_value(&mut self, tree: &WidgetNode, input_key: &str, typed: &str) {
        let Some(node) = find_node_by_key(tree, input_key) else {
            return;
        };
        let Some(bindings) = node.template_bindings() else {
            return;
        };
        let accepted = bindings
            .attributes
            .iter()
            .find(|(name, _)| name.prop() == Some(Prop::Value))
            .is_some_and(|(_, source)| {
                self.binding_yields(
                    &bindings.instance_key,
                    source,
                    bindings.locals.as_ref(),
                    typed,
                )
            });
        if accepted {
            self.input_authored_values.insert(node.id, typed.to_owned());
        }
    }

    /// Evaluate `node`'s `value` binding against current script state, if any.
    pub(super) fn evaluate_bound_input_value(&self, node: &WidgetNode) -> Option<String> {
        let bindings = node.template_bindings()?;
        let (_, source) = bindings
            .attributes
            .iter()
            .find(|(name, _)| name.prop() == Some(Prop::Value))?;
        self.evaluate_binding_text(&bindings.instance_key, source, bindings.locals.as_ref())
    }

    fn evaluate_binding_text(
        &self,
        instance: &str,
        source: &str,
        locals: Option<&std::sync::Arc<mesh_core_elements::TemplateLocals>>,
    ) -> Option<String> {
        use mesh_core_frontend::FrontendCompositionResolver;

        let expression = mesh_core_expression::compile_expression(source).ok()?;
        if let Some(result) = self
            .evaluate_template_expression_in(instance, &expression, locals)
            .filter(|result| !result.failed)
        {
            return Some(match &result.value {
                serde_json::Value::String(value) => value.clone(),
                serde_json::Value::Null => String::new(),
                value => value.to_string(),
            });
        }
        let name = source.trim();
        let name = name.strip_prefix("props.").unwrap_or(name);
        if locals.is_some_and(|locals| locals.get(name).is_some()) {
            return None;
        }
        let passed = self
            .component_prop_recipes
            .borrow()
            .get(instance)
            .and_then(|recipe| {
                let (_, source) = recipe
                    .props
                    .bindings
                    .iter()
                    .find(|(prop, _)| prop.as_str() == name)?;
                Some((recipe.parent.clone(), source.clone()))
            });
        passed.and_then(|(parent, source)| self.evaluate_binding_text(&parent, &source, None))
    }

    /// Whether `source` evaluates to `text` with the current script state. A
    /// component's props are refreshed when its parent's template is, so a
    /// binding that names a prop is followed to the parent's expression.
    fn binding_yields(
        &self,
        instance: &str,
        source: &str,
        locals: Option<&std::sync::Arc<mesh_core_elements::TemplateLocals>>,
        text: &str,
    ) -> bool {
        self.evaluate_binding_text(instance, source, locals)
            .is_some_and(|value| value == text)
    }

    pub(super) fn preserve_slider_value(
        &mut self,
        tree: &WidgetNode,
        slider_key: &str,
        value: f32,
    ) {
        if let Some(node) = find_node_by_key(tree, slider_key) {
            self.record_slider_position(node, value);
        }
    }

    fn record_slider_position(&mut self, node: &WidgetNode, value: f32) {
        // A drag can span many binding patches. Compare the final response
        // with the pre-drag value, never with the previous pointer sample.
        if let Some(script_value) = node
            .attributes
            .authored_text(Prop::Value)
            .and_then(|value| value.parse::<f32>().ok())
        {
            self.slider_script_values
                .entry(node.id)
                .or_insert(script_value);
        }
        self.slider_values.insert(node.id, value);
    }

    /// Move a slider as a key press does: `change` then `release` run with
    /// the new value.
    pub(super) fn commit_slider_value(
        &mut self,
        tree: &WidgetNode,
        slider_key: &str,
        value: f32,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        self.clear_selection();
        self.preserve_slider_value(tree, slider_key, value);
        self.invalidate_interaction_restyle();
        let mut requests =
            self.call_node_handler(tree, slider_key, "change", &[serde_json::json!(value)])?;
        requests.extend(self.call_node_handler(
            tree,
            slider_key,
            "release",
            &[serde_json::json!(value)],
        )?);
        Ok(requests)
    }

    /// Move a slider by `steps` of its step, clamped to its range.
    pub(in crate::component) fn step_slider(
        &mut self,
        tree: &WidgetNode,
        slider_key: &str,
        steps: f64,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if !is_slider_key(tree, slider_key) || !steps.is_finite() {
            return Ok(Vec::new());
        }
        let Some(state) = self.slider_behavior_state(tree, slider_key) else {
            return Ok(Vec::new());
        };
        let value = (state.value + state.step * steps).clamp(state.min, state.max);
        if value == state.value {
            return Ok(Vec::new());
        }
        self.commit_slider_value(tree, slider_key, value as f32)
    }

    /// Set a control's value as a user edit: a slider runs the handlers a key
    /// press runs, an editable input the ones typing runs. A disabled or
    /// read-only control, or any other element, is left alone.
    pub(in crate::component) fn commit_user_value(
        &mut self,
        tree: &WidgetNode,
        key: &str,
        value: &serde_json::Value,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if is_slider_key(tree, key) {
            let number = value
                .as_f64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
                .filter(|number| number.is_finite());
            let (Some(number), Some(state)) = (number, self.slider_behavior_state(tree, key))
            else {
                return Ok(Vec::new());
            };
            return self.commit_slider_value(tree, key, number.clamp(state.min, state.max) as f32);
        }
        if !is_editable_input_key(tree, key)
            || !node_can_receive_interaction(tree, key, InteractionTarget::Focus)
        {
            return Ok(Vec::new());
        }
        let Some(node) = find_node_by_key(tree, key) else {
            return Ok(Vec::new());
        };
        let text: String = match value {
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Null => String::new(),
            other => other.to_string(),
        }
        .chars()
        .filter(|character| input_accepts_char(node, *character))
        .collect();
        self.ensure_input_value_seeded(node);
        if self.input_values.get(&node.id) == Some(&text) {
            return Ok(Vec::new());
        }
        self.clear_selection();
        self.input_cursors.insert(node.id, text.len());
        self.input_preedits.remove(&node.id);
        self.input_values.insert(node.id, text.clone());
        self.invalidate_text_state();
        self.dispatch_text_input_value_handlers(tree, key, &text)
    }

    pub(super) fn update_slider_from_position(
        &mut self,
        tree: &WidgetNode,
        slider_key: &str,
        x: f32,
        y: f32,
    ) {
        if let Some((node, bounds)) = find_node_with_bounds_by_key(tree, slider_key) {
            self.update_slider_from_bounds(node, bounds, x, y);
        }
    }

    pub(super) fn update_slider_from_bounds(
        &mut self,
        node: &WidgetNode,
        bounds: (f32, f32, f32, f32),
        x: f32,
        y: f32,
    ) {
        let is_vertical = node
            .attributes
            .get(Prop::Orient)
            .map(|v| v == "vertical")
            .unwrap_or(false);
        let (left, top, right, bottom) = bounds;

        let min = node
            .attributes
            .get(Prop::Min)
            .and_then(|value: &String| value.parse::<f32>().ok())
            .unwrap_or(0.0);
        let max = node
            .attributes
            .get(Prop::Max)
            .and_then(|value: &String| value.parse::<f32>().ok())
            .unwrap_or(100.0);

        if max <= min {
            return;
        }

        let pct = if is_vertical {
            let height = (bottom - top).max(1.0);
            let local_y = (y - top).clamp(0.0, height);
            1.0 - (local_y / height).clamp(0.0, 1.0)
        } else {
            let width = (right - left).max(1.0);
            let local_x = (x - left).clamp(0.0, width);
            (local_x / width).clamp(0.0, 1.0)
        };
        let value = min + (max - min) * pct;
        self.record_slider_position(node, value);
    }

    pub(super) fn slider_value(&self, tree: &WidgetNode, slider_key: &str) -> Option<f32> {
        find_node_by_key(tree, slider_key).and_then(|node| {
            self.slider_values.get(&node.id).copied().or_else(|| {
                node.attributes
                    .get(Prop::Value)
                    .and_then(|value| value.parse::<f32>().ok())
            })
        })
    }

    pub(super) fn toggle_checked_value(&mut self, tree: &WidgetNode, key: &str) -> bool {
        let Some(node) = find_node_by_key(tree, key) else {
            return false;
        };
        let current = self
            .checked_values
            .get(&node.id)
            .copied()
            .unwrap_or_else(|| {
                node.attributes
                    .get(Prop::Checked)
                    .is_some_and(|value| matches!(value.as_str(), "true" | "1" | "checked"))
            });
        let next = !current;
        self.checked_values.insert(node.id, next);
        next
    }

    pub(super) fn toggle_checked_value_for_node(&mut self, node: &WidgetNode) -> bool {
        let current = self
            .checked_values
            .get(&node.id)
            .copied()
            .unwrap_or_else(|| {
                node.attributes
                    .get(Prop::Checked)
                    .is_some_and(|value| matches!(value.as_str(), "true" | "1" | "checked"))
            });
        let next = !current;
        self.checked_values.insert(node.id, next);
        next
    }

    pub(super) fn source_tag_for_key<'a>(
        &self,
        tree: &'a WidgetNode,
        key: &str,
    ) -> Option<&'a str> {
        find_node_by_key(tree, key).map(source_element_tag)
    }

    pub(super) fn is_checkable_choice_key(&self, tree: &WidgetNode, key: &str) -> bool {
        find_node_by_key(tree, key).is_some_and(|node| {
            node_is_source(node, &["switch", "checkbox"])
                || matches!(node.tag.as_str(), "switch" | "checkbox")
        })
    }

    pub(super) fn is_radio_key(&self, tree: &WidgetNode, key: &str) -> bool {
        find_node_by_key(tree, key).is_some_and(|node| node_is_source(node, &["radio"]))
    }

    pub(super) fn is_option_key(&self, tree: &WidgetNode, key: &str) -> bool {
        find_node_by_key(tree, key).is_some_and(|node| node_is_source(node, &["option"]))
    }

    /// Whether activating `key` toggles or picks it: a switch, checkbox,
    /// radio or option.
    pub(in crate::component) fn is_choice_key(&self, tree: &WidgetNode, key: &str) -> bool {
        self.is_checkable_choice_key(tree, key)
            || self.is_radio_key(tree, key)
            || self.is_option_key(tree, key)
    }

    /// Toggle or pick a native choice as a press on it does.
    pub(in crate::component) fn activate_choice(
        &mut self,
        tree: &WidgetNode,
        key: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        self.invalidate_interaction_restyle();
        if self.is_option_key(tree, key) {
            self.activate_option_choice(tree, key)
        } else if self.is_radio_key(tree, key) {
            self.activate_radio_choice(tree, key)
        } else {
            let value = self.toggle_checked_value(tree, key);
            self.call_node_handler(tree, key, "change", &[serde_json::json!(value)])
        }
    }

    /// Place the caret of the input at `key` at `focus` and the other end of
    /// its selection at `anchor`, in characters of its text.
    pub(in crate::component) fn select_input_text(
        &mut self,
        tree: &WidgetNode,
        key: &str,
        anchor: usize,
        focus: usize,
    ) {
        if !is_input_key(tree, key)
            || !node_can_receive_interaction(tree, key, InteractionTarget::Focus)
        {
            return;
        }
        let Some(node) = find_node_by_key(tree, key) else {
            return;
        };
        self.ensure_input_value_seeded(node);
        let value = self.input_values.get(&node.id).map_or("", String::as_str);
        let byte = |characters: usize| {
            value
                .char_indices()
                .nth(characters)
                .map_or(value.len(), |(index, _)| index)
        };
        let (anchor, focus) = (byte(anchor), byte(focus));
        self.clear_selection();
        self.input_preedits.remove(&node.id);
        self.input_cursors.insert(node.id, focus);
        self.set_input_selection_anchor(node.id, (anchor != focus).then_some(anchor));
        self.invalidate_text_state();
    }

    /// Type `text` over the selection of the input at `key`, or at its caret,
    /// running the handlers typing runs.
    pub(in crate::component) fn replace_input_selection(
        &mut self,
        tree: &WidgetNode,
        key: &str,
        text: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if !is_editable_input_key(tree, key)
            || !node_can_receive_interaction(tree, key, InteractionTarget::Focus)
        {
            return Ok(Vec::new());
        }
        let Some(node) = find_node_by_key(tree, key) else {
            return Ok(Vec::new());
        };
        let text: String = text
            .chars()
            .filter(|character| input_accepts_char(node, *character))
            .collect();
        self.ensure_input_value_seeded(node);
        self.clear_selection();
        self.input_preedits.remove(&node.id);
        let current = self.insert_input_text(node.id, &text);
        self.invalidate_text_state();
        self.dispatch_text_input_value_handlers(tree, key, &current)
    }

    pub(in crate::component) fn is_menu_item_key(&self, tree: &WidgetNode, key: &str) -> bool {
        find_node_by_key(tree, key).is_some_and(|node| {
            node_is_source(node, &["menu-item", "command-item", "preference-row"])
        })
    }

    pub(in crate::component) fn is_container_collection_item_key(
        &self,
        tree: &WidgetNode,
        key: &str,
    ) -> bool {
        find_node_by_key(tree, key).is_some_and(|node| node_is_source(node, &["tab", "list-item"]))
    }

    pub(in crate::component) fn dispatch_activation_handlers(
        &mut self,
        tree: &WidgetNode,
        key: &str,
        click_event: serde_json::Value,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if !node_can_receive_activation(tree, key) {
            return Ok(Vec::new());
        }
        let mut requests = Vec::new();
        if find_click_handler(tree, key).is_some() {
            requests.extend(self.call_node_handler(tree, key, "click", &[click_event.clone()])?);
        }
        requests.extend(self.call_node_handler(tree, key, "activate", &[click_event])?);
        Ok(requests)
    }

    pub(in crate::component) fn dispatch_resolved_activation_handlers(
        &mut self,
        tree: &WidgetNode,
        node_key: &str,
        node: &WidgetNode,
        click_event: serde_json::Value,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if !node_can_receive_activation(tree, node_key) {
            return Ok(Vec::new());
        }
        let mut requests = Vec::new();
        requests.extend(self.call_resolved_node_handler(node, "click", &[click_event.clone()])?);
        requests.extend(self.call_resolved_node_handler(node, "activate", &[click_event])?);
        Ok(requests)
    }

    pub(in crate::component) fn dispatch_pressed_activation_handlers(
        &mut self,
        target: &PressedTargetSnapshot,
        click_event: serde_json::Value,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let mut requests = Vec::new();
        if let Some(handler) = &target.click_handler {
            requests.extend(self.call_pressed_handler(handler, click_event.clone())?);
        }
        if let Some(handler) = &target.activate_handler {
            requests.extend(self.call_pressed_handler(handler, click_event)?);
        }
        Ok(requests)
    }

    pub(in crate::component) fn call_pressed_click_handler(
        &mut self,
        target: &PressedTargetSnapshot,
        click_event: serde_json::Value,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        target
            .click_handler
            .as_ref()
            .map(|handler| self.call_pressed_handler(handler, click_event))
            .unwrap_or_else(|| Ok(Vec::new()))
    }

    pub(super) fn call_pressed_handler(
        &mut self,
        handler: &PressedHandlerSnapshot,
        event_arg: serde_json::Value,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let mut args = handler.args.clone();
        args.push(event_arg);
        let args = self.events_in_script_units(&args).into_owned();
        self.call_handler_target(&handler.handler, &args)
    }

    pub(in crate::component) fn activate_option_choice(
        &mut self,
        tree: &WidgetNode,
        option_key: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(option) = find_node_by_key(tree, option_key) else {
            return Ok(Vec::new());
        };
        self.activate_option_choice_for_node(tree, option_key, option)
    }

    pub(super) fn activate_option_choice_for_node(
        &mut self,
        tree: &WidgetNode,
        option_key: &str,
        option: &WidgetNode,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if !node_can_receive_activation(tree, option_key) {
            return Ok(Vec::new());
        }
        let value = option
            .attributes
            .get(Prop::Value)
            .cloned()
            .or_else(|| option.attributes.get(Prop::Label).cloned())
            .unwrap_or_default();
        self.checked_values.insert(option.id, true);

        let Some((select_key, select_id)) = ancestor_source_target(tree, option_key, &["select"])
        else {
            return self.call_node_handler(tree, option_key, "change", &[serde_json::json!(value)]);
        };
        self.input_values.insert(select_id, value.clone());
        let mut requests = self.call_node_handler(
            tree,
            &select_key,
            "change",
            &[serde_json::json!(value.clone())],
        )?;
        requests.extend(self.call_node_handler(
            tree,
            option_key,
            "change",
            &[serde_json::json!(value)],
        )?);
        self.invalidate_text_state();
        Ok(requests)
    }

    pub(in crate::component) fn activate_radio_choice(
        &mut self,
        tree: &WidgetNode,
        radio_key: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(radio) = find_node_by_key(tree, radio_key) else {
            return Ok(Vec::new());
        };
        self.activate_radio_choice_for_node(tree, radio_key, radio)
    }

    pub(super) fn activate_radio_choice_for_node(
        &mut self,
        tree: &WidgetNode,
        radio_key: &str,
        radio: &WidgetNode,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if !node_can_receive_activation(tree, radio_key) {
            return Ok(Vec::new());
        }
        let value = radio
            .attributes
            .get(Prop::Value)
            .cloned()
            .unwrap_or_default();
        if let Some((group_key, group_id)) =
            ancestor_source_target(tree, radio_key, &["radio-group"])
        {
            for sibling_id in descendant_source_node_ids(tree, &group_key, &["radio"]) {
                self.checked_values.insert(sibling_id, false);
            }
            self.input_values.insert(group_id, value.clone());
            self.checked_values.insert(radio.id, true);
            let mut requests = self.call_node_handler(
                tree,
                &group_key,
                "change",
                &[serde_json::json!(value.clone())],
            )?;
            requests.extend(self.call_node_handler(
                tree,
                radio_key,
                "change",
                &[serde_json::json!(value)],
            )?);
            self.invalidate_interaction_restyle();
            return Ok(requests);
        }

        self.checked_values.insert(radio.id, true);
        self.invalidate_interaction_restyle();
        self.call_node_handler(tree, radio_key, "change", &[serde_json::json!(value)])
    }

    pub(super) fn rove_focus_within_parent(
        &self,
        tree: &WidgetNode,
        key: &str,
        step: mesh_core_interaction::RovingStep,
    ) -> Option<String> {
        let source = self.source_tag_for_key(tree, key)?;
        let item_tags: &[&str] = if source == "option" {
            &["option"]
        } else if matches!(source, "menu-item" | "command-item" | "preference-row") {
            &["menu-item", "command-item", "preference-row"]
        } else {
            return rove_aria_menu_focus(tree, key, step);
        };
        sibling_source_key(tree, key, item_tags, step)
    }

    fn pointer_handler_hit<'t>(
        &self,
        tree: &'t WidgetNode,
        x: f32,
        y: f32,
        event_name: &str,
    ) -> Option<mesh_core_interaction::PointerEventHandlerHit<'t>> {
        mesh_core_interaction::pointer_event_handler_hit_pruned(
            tree,
            x,
            y,
            event_name,
            self.painted_extents()
                .as_ref()
                .map(|extents| extents as &dyn mesh_core_interaction::PaintedExtents),
        )
    }

    pub(in crate::component) fn pointer_event_target_key(
        &self,
        tree: &WidgetNode,
        x: f32,
        y: f32,
    ) -> Option<String> {
        if self.surface_exiting {
            return None;
        }
        let key = mesh_core_interaction::pointer_press_hit_pruned(
            tree,
            x,
            y,
            self.painted_extents()
                .as_ref()
                .map(|extents| extents as &dyn mesh_core_interaction::PaintedExtents),
        )
        .target
        .map(|target| target.key.to_owned())?;
        if is_under_exiting_class(tree, &key) {
            return None;
        }
        Some(key)
    }

    pub(in crate::component) fn captured_release_key(
        &self,
        tree: &WidgetNode,
        x: f32,
        y: f32,
    ) -> Option<String> {
        captured_release_key(
            tree,
            self.pointer_down_target
                .as_ref()
                .map(|target| target.key.as_str()),
            self.pointer_down_bounds,
            x,
            y,
        )
    }

    pub(in crate::component) fn build_click_event(
        &self,
        tree: &WidgetNode,
        node_key: &str,
        x: f32,
        y: f32,
    ) -> serde_json::Value {
        let target = find_node_by_key(tree, node_key);
        let bounds =
            find_node_bounds_by_key(tree, node_key, 0.0, 0.0).unwrap_or((0.0, 0.0, 0.0, 0.0));
        self.build_click_event_for(tree, node_key, target, bounds, x, y)
    }

    /// Same event shape as `build_click_event`, but takes an already-resolved
    /// node + bounds so a caller holding several keys (e.g. hover-transition
    /// dispatch) doesn't re-walk the tree per key.
    pub(in crate::component) fn build_click_event_for(
        &self,
        tree: &WidgetNode,
        node_key: &str,
        target: Option<&WidgetNode>,
        bounds: (f32, f32, f32, f32),
        x: f32,
        y: f32,
    ) -> serde_json::Value {
        let (dx, dy) = self.child_input_offset.unwrap_or_default();
        let (left, top, right, bottom) = bounds;
        let (left, top, right, bottom) = (left - dx, top - dy, right - dx, bottom - dy);
        let (x, y) = (x - dx, y - dy);
        let width = (right - left).max(0.0);
        let height = (bottom - top).max(0.0);
        let bounds = serde_json::json!({
            "left": left,
            "top": top,
            "right": right,
            "bottom": bottom,
            "width": width,
            "height": height,
        });
        let position = serde_json::json!({
            "margin_left": left.round() as i32,
            "margin_bottom": bottom.round() as i32,
            "width": width.round() as i32,
            "height": height.round() as i32,
        });
        let tag = target.map(|node| node.tag.clone()).unwrap_or_default();
        let mut current_target = target
            .map(|node| element_snapshot_json(node, left - node.layout.x, top - node.layout.y))
            .unwrap_or_else(|| serde_json::json!({}));
        if let Some(object) = current_target.as_object_mut() {
            object.insert(
                "key".into(),
                serde_json::Value::String(node_key.to_string()),
            );
            object.insert("tag".into(), serde_json::Value::String(tag.clone()));
            object.insert("bounds".into(), bounds.clone());
            object.insert("position".into(), position.clone());
        }

        serde_json::json!({
            "type": "click",
            "pointer": {
                "x": x,
                "y": y,
            },
            "surface": {
                "id": self.surface_id(),
                "width": tree.layout.width,
                "height": tree.layout.height,
            },
            "current": {
                "key": node_key,
                "tag": tag,
                "bounds": bounds,
                "position": position,
            },
            "current_target": current_target
        })
    }

    pub(in crate::component) fn build_click_event_for_button(
        &self,
        tree: &WidgetNode,
        node_key: &str,
        target: Option<&WidgetNode>,
        bounds: (f32, f32, f32, f32),
        x: f32,
        y: f32,
        button: u32,
    ) -> serde_json::Value {
        let mut event = self.build_click_event_for(tree, node_key, target, bounds, x, y);
        if let Some(pointer) = event
            .get_mut("pointer")
            .and_then(|value| value.as_object_mut())
        {
            pointer.insert("button".into(), serde_json::json!(button));
        }
        event
    }

    pub(in crate::component) fn pressed_target_snapshot(
        &self,
        key: &str,
        node: &WidgetNode,
        bounds: (f32, f32, f32, f32),
    ) -> PressedTargetSnapshot {
        let (dx, dy) = self.child_input_offset.unwrap_or_default();
        let (left, top, right, bottom) = bounds;
        let mut snapshot = PressedTargetSnapshot::from_node(
            key, node, (left - dx, top - dy, right - dx, bottom - dy),
        );
        // Capture geometry stays in the coordinates used by hit testing.
        snapshot.bounds = bounds;
        snapshot
    }

    pub(in crate::component) fn build_click_event_for_pressed_target(
        &self,
        tree: &WidgetNode,
        target: &PressedTargetSnapshot,
        x: f32,
        y: f32,
    ) -> serde_json::Value {
        let (dx, dy) = self.child_input_offset.unwrap_or_default();
        let (x, y) = (x - dx, y - dy);
        let bounds = &target.current_target["bounds"];
        let position = &target.current_target["position"];

        serde_json::json!({
            "type": "click",
            "pointer": {
                "x": x,
                "y": y,
            },
            "surface": {
                "id": self.surface_id(),
                "width": tree.layout.width,
                "height": tree.layout.height,
            },
            "current": {
                "key": target.key,
                "tag": target.tag,
                "bounds": bounds,
                "position": position,
            },
            "current_target": target.current_target
        })
    }

    pub(in crate::component) fn build_click_event_for_pressed_target_button(
        &self,
        tree: &WidgetNode,
        target: &PressedTargetSnapshot,
        x: f32,
        y: f32,
        button: u32,
    ) -> serde_json::Value {
        let mut event = self.build_click_event_for_pressed_target(tree, target, x, y);
        if let Some(pointer) = event
            .get_mut("pointer")
            .and_then(|value| value.as_object_mut())
        {
            pointer.insert("button".into(), serde_json::json!(button));
        }
        event
    }

    pub(super) fn build_focus_event(
        &self,
        tree: &WidgetNode,
        node_key: &str,
        event_type: &str,
    ) -> serde_json::Value {
        let target = find_node_by_key(tree, node_key);
        let (left, top, right, bottom) =
            find_node_bounds_by_key(tree, node_key, 0.0, 0.0).unwrap_or((0.0, 0.0, 0.0, 0.0));
        let width = (right - left).max(0.0);
        let height = (bottom - top).max(0.0);
        let bounds = serde_json::json!({
            "left": left,
            "top": top,
            "right": right,
            "bottom": bottom,
            "width": width,
            "height": height,
        });
        let position = serde_json::json!({
            "margin_left": left.round() as i32,
            "margin_bottom": bottom.round() as i32,
            "width": width.round() as i32,
            "height": height.round() as i32,
        });
        let tag = target.map(|node| node.tag.clone()).unwrap_or_default();
        let mut current_target = target
            .map(|node| element_snapshot_json(node, left - node.layout.x, top - node.layout.y))
            .unwrap_or_else(|| serde_json::json!({}));
        if let Some(object) = current_target.as_object_mut() {
            object.insert(
                "key".into(),
                serde_json::Value::String(node_key.to_string()),
            );
            object.insert("tag".into(), serde_json::Value::String(tag.clone()));
            object.insert("bounds".into(), bounds.clone());
            object.insert("position".into(), position.clone());
        }

        serde_json::json!({
            "type": event_type,
            "surface": {
                "id": self.surface_id(),
                "width": tree.layout.width,
                "height": tree.layout.height,
            },
            "current": {
                "key": node_key,
                "tag": tag,
                "bounds": bounds,
                "position": position,
            },
            "current_target": current_target
        })
    }

    pub(super) fn dispatch_scroll_handler(
        &mut self,
        tree: &WidgetNode,
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        let Some(hit) = self.pointer_handler_hit(tree, x, y, "scroll") else {
            return Ok(None);
        };
        let (left, top, right, bottom) = hit.bounds;
        let width = (right - left).max(0.0);
        let height = (bottom - top).max(0.0);
        let bounds = serde_json::json!({
            "left": left,
            "top": top,
            "right": right,
            "bottom": bottom,
            "width": width,
            "height": height,
        });
        let event = serde_json::json!({
            "type": "scroll",
            "pointer": {
                "x": x,
                "y": y,
            },
            "delta": {
                "x": dx,
                "y": dy,
            },
            "surface": {
                "id": self.surface_id(),
                "width": tree.layout.width,
                "height": tree.layout.height,
            },
            "current": {
                "key": hit.key,
                "tag": hit.node.tag,
                "bounds": bounds,
            }
        });
        self.call_resolved_node_handler(hit.node, "scroll", &[event])
            .map(Some)
    }

    /// Whether the scroll region under the pointer lies inside the element
    /// whose `onscroll` would run and still has room in the motion's direction.
    /// The inner of the two takes the motion; the handler gets what the region
    /// cannot use. `dx` and `dy` are in pixels.
    pub(super) fn scroll_region_inside_handler_moves(
        &self,
        tree: &WidgetNode,
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    ) -> bool {
        fn holds(node: &WidgetNode, id: NodeId) -> bool {
            node.children
                .iter()
                .any(|child| child.id == id || holds(child, id))
        }
        let Some(handler) = self.pointer_handler_hit(tree, x, y, "scroll") else {
            return false;
        };
        let Some(region) = find_scrollable_at_with_limits(tree, x, y) else {
            return false;
        };
        if !holds(handler.node, region.node_id) {
            return false;
        }
        let position = self
            .scroll_animations
            .get(&region.node_id)
            .map(|animation| animation.target)
            .or_else(|| self.scroll_offsets.get(&region.node_id).copied())
            .unwrap_or_default();
        let moves = |position: f32, delta: f32, max: f32| {
            ((position - delta).clamp(0.0, max) - position).abs() > f32::EPSILON
        };
        moves(position.x, dx, region.max_x) || moves(position.y, dy, region.max_y)
    }

    /// Deliver touchpad motion to an element that handles only `onscroll`.
    ///
    /// Finger deltas arrive as a stream of fractional pixels; a handler that
    /// steps a value per event would race through its range. The motion is
    /// collected and sent as one wheel notch per [`WHEEL_AXIS_UNITS_PER_DETENT`].
    /// `Some` means an `onscroll` element owns the motion, even before it
    /// adds up to a step, so an enclosing scroll region does not also move.
    pub(super) fn dispatch_finger_scroll_steps(
        &mut self,
        tree: &WidgetNode,
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        let Some(hit) = self.pointer_handler_hit(tree, x, y, "scroll") else {
            self.finger_scroll_steps = None;
            return Ok(None);
        };
        let (mut total_x, mut total_y) = match self.finger_scroll_steps.take() {
            Some((key, total_x, total_y)) if key == hit.key => (total_x, total_y),
            _ => (0.0, 0.0),
        };
        total_x += dx;
        total_y += dy;
        let notches = |total: f32| (total / WHEEL_AXIS_UNITS_PER_DETENT).trunc();
        let (step_x, step_y) = (notches(total_x), notches(total_y));
        total_x -= step_x * WHEEL_AXIS_UNITS_PER_DETENT;
        total_y -= step_y * WHEEL_AXIS_UNITS_PER_DETENT;
        self.finger_scroll_steps = Some((hit.key.to_string(), total_x, total_y));
        if step_x == 0.0 && step_y == 0.0 {
            return Ok(Some(Vec::new()));
        }
        self.dispatch_scroll_handler(
            tree,
            x,
            y,
            step_x * WHEEL_AXIS_UNITS_PER_DETENT,
            step_y * WHEEL_AXIS_UNITS_PER_DETENT,
        )
        .map(|requests| Some(requests.unwrap_or_default()))
    }

    pub(super) fn dispatch_two_finger_scroll_handler(
        &mut self,
        tree: &WidgetNode,
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        let Some(hit) = self.pointer_handler_hit(tree, x, y, "twofingerscroll") else {
            return Ok(None);
        };
        let event = add_event_fields(
            self.build_click_event_for(tree, hit.key, Some(hit.node), hit.bounds, x, y),
            serde_json::json!({
                "type": "twofingerscroll",
                "delta": { "x": dx, "y": dy },
            }),
        );
        self.call_resolved_node_handler(hit.node, "twofingerscroll", &[event])
            .map(Some)
    }

    pub(super) fn dispatch_swipe_begin(
        &mut self,
        tree: &WidgetNode,
        fingers: u32,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(target) = self.capture_gesture_target(tree, "swipe", fingers) else {
            self.release_gesture_owner(None);
            self.gesture_capture = None;
            return Ok(Vec::new());
        };
        let Some(node_id) = find_node_by_key(tree, &target.node_key).map(|node| node.id) else {
            return Ok(Vec::new());
        };
        if !self.claim_gesture_owner(node_id, GestureKind::Swipe) {
            return Ok(Vec::new());
        }
        let Some((node, event)) = self.gesture_event(tree, &target, "swipe") else {
            self.release_gesture_owner(Some(node_id));
            return Ok(Vec::new());
        };
        let event = add_event_fields(
            event,
            serde_json::json!({
                "phase": "start",
                "fingers": fingers,
                "delta": { "x": 0.0, "y": 0.0 },
                "total_delta": { "x": 0.0, "y": 0.0 },
                "cancelled": false,
            }),
        );
        let requests = match self.call_resolved_node_handler(node, "swipe", &[event]) {
            Ok(requests) => requests,
            Err(error) => {
                self.release_gesture_owner(Some(node_id));
                return Err(error);
            }
        };
        self.gesture_capture = Some(GestureCapture::Swipe {
            target,
            dx: 0.0,
            dy: 0.0,
        });
        Ok(requests)
    }

    pub(super) fn dispatch_swipe_update(
        &mut self,
        tree: &WidgetNode,
        dx: f32,
        dy: f32,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(mut capture) = self.gesture_capture.take() else {
            return Ok(Vec::new());
        };
        let result = match &mut capture {
            GestureCapture::Swipe {
                target,
                dx: total_dx,
                dy: total_dy,
            } => {
                *total_dx += dx;
                *total_dy += dy;
                let Some((node, event)) = self.gesture_event(tree, target, "swipe") else {
                    return Ok(Vec::new());
                };
                let event = add_event_fields(
                    event,
                    serde_json::json!({
                        "phase": "move",
                        "fingers": target.fingers,
                        "delta": { "x": dx, "y": dy },
                        "total_delta": { "x": *total_dx, "y": *total_dy },
                        "cancelled": false,
                    }),
                );
                self.call_resolved_node_handler(node, "swipe", &[event])
            }
            _ => Ok(Vec::new()),
        };
        self.gesture_capture = Some(capture);
        result
    }

    pub(super) fn dispatch_swipe_end(
        &mut self,
        tree: &WidgetNode,
        cancelled: bool,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(GestureCapture::Swipe { target, dx, dy }) = self.gesture_capture.take() else {
            return Ok(Vec::new());
        };
        self.release_gesture_owner(None);
        let Some((node, event)) = self.gesture_event(tree, &target, "swipe") else {
            return Ok(Vec::new());
        };
        let elapsed = target.started_at.elapsed().as_secs_f32().max(0.001);
        let event = add_event_fields(
            event,
            serde_json::json!({
                "phase": "end",
                "fingers": target.fingers,
                "delta": { "x": 0.0, "y": 0.0 },
                "total_delta": { "x": dx, "y": dy },
                "direction": dominant_direction(dx, dy),
                "velocity": { "x": dx / elapsed, "y": dy / elapsed },
                "duration": elapsed,
                "cancelled": cancelled,
            }),
        );
        self.call_resolved_node_handler(node, "swipe", &[event])
    }

    pub(super) fn dispatch_pinch_begin(
        &mut self,
        tree: &WidgetNode,
        fingers: u32,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(target) = self.capture_gesture_target(tree, "pinch", fingers) else {
            self.release_gesture_owner(None);
            self.gesture_capture = None;
            return Ok(Vec::new());
        };
        let Some(node_id) = find_node_by_key(tree, &target.node_key).map(|node| node.id) else {
            return Ok(Vec::new());
        };
        if !self.claim_gesture_owner(node_id, GestureKind::Pinch) {
            return Ok(Vec::new());
        }
        let Some((node, event)) = self.gesture_event(tree, &target, "pinch") else {
            self.release_gesture_owner(Some(node_id));
            return Ok(Vec::new());
        };
        let event = add_event_fields(
            event,
            serde_json::json!({
                "phase": "start",
                "fingers": fingers,
                "delta": { "x": 0.0, "y": 0.0 },
                "scale": 1.0,
                "rotation": 0.0,
                "cancelled": false,
            }),
        );
        let requests = match self.call_resolved_node_handler(node, "pinch", &[event]) {
            Ok(requests) => requests,
            Err(error) => {
                self.release_gesture_owner(Some(node_id));
                return Err(error);
            }
        };
        self.gesture_capture = Some(GestureCapture::Pinch {
            target,
            dx: 0.0,
            dy: 0.0,
            scale: 1.0,
            rotation: 0.0,
        });
        Ok(requests)
    }

    pub(super) fn dispatch_pinch_update(
        &mut self,
        tree: &WidgetNode,
        dx: f32,
        dy: f32,
        scale: f32,
        rotation: f32,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(mut capture) = self.gesture_capture.take() else {
            return Ok(Vec::new());
        };
        let result = match &mut capture {
            GestureCapture::Pinch {
                target,
                dx: total_dx,
                dy: total_dy,
                scale: current_scale,
                rotation: current_rotation,
            } => {
                *total_dx += dx;
                *total_dy += dy;
                *current_scale = scale;
                *current_rotation = rotation;
                let Some((node, event)) = self.gesture_event(tree, target, "pinch") else {
                    return Ok(Vec::new());
                };
                let event = add_event_fields(
                    event,
                    serde_json::json!({
                        "phase": "move",
                        "fingers": target.fingers,
                        "delta": { "x": dx, "y": dy },
                        "total_delta": { "x": *total_dx, "y": *total_dy },
                        "scale": scale,
                        "rotation": rotation,
                        "cancelled": false,
                    }),
                );
                self.call_resolved_node_handler(node, "pinch", &[event])
            }
            _ => Ok(Vec::new()),
        };
        self.gesture_capture = Some(capture);
        result
    }

    pub(super) fn dispatch_pinch_end(
        &mut self,
        tree: &WidgetNode,
        cancelled: bool,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(GestureCapture::Pinch {
            target,
            dx,
            dy,
            scale,
            rotation,
        }) = self.gesture_capture.take()
        else {
            return Ok(Vec::new());
        };
        self.release_gesture_owner(None);
        let Some((node, event)) = self.gesture_event(tree, &target, "pinch") else {
            return Ok(Vec::new());
        };
        let event = add_event_fields(
            event,
            serde_json::json!({
                "phase": "end",
                "fingers": target.fingers,
                "delta": { "x": 0.0, "y": 0.0 },
                "total_delta": { "x": dx, "y": dy },
                "scale": scale,
                "rotation": rotation,
                "cancelled": cancelled,
            }),
        );
        self.call_resolved_node_handler(node, "pinch", &[event])
    }

    pub(super) fn dispatch_hold_begin(
        &mut self,
        tree: &WidgetNode,
        fingers: u32,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(target) = self.capture_gesture_target(tree, "hold", fingers) else {
            self.release_gesture_owner(None);
            self.gesture_capture = None;
            return Ok(Vec::new());
        };
        let Some(node_id) = find_node_by_key(tree, &target.node_key).map(|node| node.id) else {
            return Ok(Vec::new());
        };
        if !self.claim_gesture_owner(node_id, GestureKind::Hold) {
            return Ok(Vec::new());
        }
        let Some((node, event)) = self.gesture_event(tree, &target, "hold") else {
            self.release_gesture_owner(Some(node_id));
            return Ok(Vec::new());
        };
        let event = add_event_fields(
            event,
            serde_json::json!({
                "phase": "start",
                "fingers": fingers,
                "duration": 0.0,
                "cancelled": false,
            }),
        );
        let requests = match self.call_resolved_node_handler(node, "hold", &[event]) {
            Ok(requests) => requests,
            Err(error) => {
                self.release_gesture_owner(Some(node_id));
                return Err(error);
            }
        };
        self.gesture_capture = Some(GestureCapture::Hold { target });
        Ok(requests)
    }

    pub(super) fn dispatch_hold_end(
        &mut self,
        tree: &WidgetNode,
        cancelled: bool,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(GestureCapture::Hold { target }) = self.gesture_capture.take() else {
            return Ok(Vec::new());
        };
        self.release_gesture_owner(None);
        let Some((node, event)) = self.gesture_event(tree, &target, "hold") else {
            return Ok(Vec::new());
        };
        let event = add_event_fields(
            event,
            serde_json::json!({
                "phase": "end",
                "fingers": target.fingers,
                "duration": target.started_at.elapsed().as_secs_f32(),
                "cancelled": cancelled,
            }),
        );
        self.call_resolved_node_handler(node, "hold", &[event])
    }

    fn capture_gesture_target(
        &self,
        tree: &WidgetNode,
        event_name: &str,
        fingers: u32,
    ) -> Option<GestureTargetCapture> {
        let (x, y) = self.hovered_pos;
        let hit = self.pointer_handler_hit(tree, x, y, event_name)?;
        Some(GestureTargetCapture {
            node_key: hit.key.to_string(),
            fingers,
            started_at: mesh_core_scripting::clock::now(),
            pointer: (x, y),
        })
    }

    fn gesture_event<'a>(
        &self,
        tree: &'a WidgetNode,
        target: &GestureTargetCapture,
        event_name: &str,
    ) -> Option<(&'a WidgetNode, serde_json::Value)> {
        let (node, bounds) = find_node_with_bounds_by_key(tree, &target.node_key)?;
        if !node_has_handler(node, event_name) {
            return None;
        }
        let event = self.build_click_event_for(
            tree,
            &target.node_key,
            Some(node),
            bounds,
            target.pointer.0,
            target.pointer.1,
        );
        Some((
            node,
            add_event_fields(event, serde_json::json!({ "type": event_name })),
        ))
    }

    pub(super) fn dispatch_touch_down(
        &mut self,
        tree: &WidgetNode,
        id: i32,
        x: f32,
        y: f32,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let single_touch = self.active_touches.is_empty();
        if !single_touch {
            for touch in self.touch_gestures.values_mut() {
                touch.eligible = false;
            }
        }
        self.active_touches.insert(id, (x, y));
        let Some(node_key) = touch_target_key(tree, x, y) else {
            return Ok(Vec::new());
        };
        let Some(node_id) = find_node_by_key(tree, &node_key).map(|node| node.id) else {
            return Ok(Vec::new());
        };
        if !self.claim_touch_owner(id, node_id) {
            return Ok(Vec::new());
        }
        self.touch_targets.insert(id, node_key.clone());
        let long_press_enabled = find_node_by_key(tree, &node_key)
            .is_some_and(|node| node_has_handler(node, "longpress"));
        self.touch_gestures.insert(
            id,
            TouchGestureCapture {
                node_key,
                started_at: mesh_core_scripting::clock::now(),
                origin: (x, y),
                point: (x, y),
                eligible: single_touch,
                long_press_enabled,
                long_press_fired: false,
            },
        );
        self.dispatch_touch_to_captured(tree, "touchstart", id, (x, y), false)
    }

    pub(super) fn dispatch_touch_move(
        &mut self,
        tree: &WidgetNode,
        id: i32,
        x: f32,
        y: f32,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        self.active_touches.insert(id, (x, y));
        if let Some(touch) = self.touch_gestures.get_mut(&id) {
            touch.point = (x, y);
            if touch_distance(touch.origin, touch.point) > TOUCH_SLOP {
                touch.eligible = false;
            }
        }
        self.dispatch_touch_to_captured(tree, "touchmove", id, (x, y), false)
    }

    pub(super) fn dispatch_touch_up(
        &mut self,
        tree: &WidgetNode,
        id: i32,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let point = self.active_touches.remove(&id).unwrap_or(self.hovered_pos);
        self.release_touch_owner(id);
        let mut requests = self.dispatch_touch_to_captured(tree, "touchend", id, point, false)?;
        if let Some(touch) = self.touch_gestures.remove(&id) {
            let duration = touch.started_at.elapsed();
            if touch.eligible
                && touch.long_press_enabled
                && !touch.long_press_fired
                && duration >= LONG_PRESS_DELAY
            {
                requests.extend(self.dispatch_touch_convenience_event(
                    tree,
                    &touch.node_key,
                    "longpress",
                    id,
                    point,
                    duration,
                    1,
                )?);
            } else if touch.eligible && !touch.long_press_fired && duration <= TAP_MAX_DURATION {
                let is_double = self.last_tap.as_ref().is_some_and(|previous| {
                    previous.node_key == touch.node_key
                        && previous.at.elapsed() <= DOUBLE_TAP_DELAY
                        && touch_distance(previous.point, point) <= TOUCH_SLOP
                });
                requests.extend(self.dispatch_touch_convenience_event(
                    tree,
                    &touch.node_key,
                    "tap",
                    id,
                    point,
                    duration,
                    if is_double { 2 } else { 1 },
                )?);
                requests.extend(self.dispatch_synthesized_touch_click(
                    tree,
                    &touch.node_key,
                    point,
                )?);
                if is_double {
                    requests.extend(self.dispatch_touch_convenience_event(
                        tree,
                        &touch.node_key,
                        "doubletap",
                        id,
                        point,
                        duration,
                        2,
                    )?);
                    self.last_tap = None;
                } else {
                    self.last_tap = Some(TapRecord {
                        node_key: touch.node_key,
                        at: mesh_core_scripting::clock::now(),
                        point,
                    });
                }
            }
        }
        self.touch_targets.remove(&id);
        Ok(requests)
    }

    pub(super) fn dispatch_touch_cancel(
        &mut self,
        tree: &WidgetNode,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let changed = self.touch_points_json();
        let mut keys: Vec<String> = self.touch_targets.values().cloned().collect();
        keys.sort();
        keys.dedup();
        self.active_touches.clear();
        let touch_ids = self.touch_targets.keys().copied().collect::<Vec<_>>();
        self.release_touch_owners(&touch_ids);
        self.touch_targets.clear();
        self.touch_gestures.clear();
        self.last_tap = None;

        let mut requests = Vec::new();
        for key in keys {
            let Some((node, bounds)) = find_node_with_bounds_by_key(tree, &key) else {
                continue;
            };
            if !node_has_handler(node, "touchcancel") {
                continue;
            }
            let event = add_event_fields(
                self.build_click_event_for(
                    tree,
                    &key,
                    Some(node),
                    bounds,
                    self.hovered_pos.0,
                    self.hovered_pos.1,
                ),
                serde_json::json!({
                    "type": "touchcancel",
                    "touches": [],
                    "changed_touches": changed,
                    "cancelled": true,
                }),
            );
            requests.extend(self.call_resolved_node_handler(node, "touchcancel", &[event])?);
        }
        Ok(requests)
    }

    pub(in crate::component) fn due_long_presses(
        &mut self,
        now: Instant,
    ) -> Vec<(i32, String, (f32, f32), Duration)> {
        let mut due = Vec::new();
        for (id, touch) in &mut self.touch_gestures {
            let duration = now.saturating_duration_since(touch.started_at);
            if touch.eligible
                && touch.long_press_enabled
                && !touch.long_press_fired
                && duration >= LONG_PRESS_DELAY
            {
                touch.long_press_fired = true;
                due.push((*id, touch.node_key.clone(), touch.point, duration));
            }
        }
        due
    }

    pub(in crate::component) fn dispatch_due_long_presses(
        &mut self,
        tree: &WidgetNode,
        due: Vec<(i32, String, (f32, f32), Duration)>,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let mut requests = Vec::new();
        for (id, node_key, point, duration) in due {
            requests.extend(self.dispatch_touch_convenience_event(
                tree,
                &node_key,
                "longpress",
                id,
                point,
                duration,
                1,
            )?);
        }
        Ok(requests)
    }

    fn dispatch_touch_convenience_event(
        &mut self,
        tree: &WidgetNode,
        node_key: &str,
        event_name: &str,
        id: i32,
        point: (f32, f32),
        duration: Duration,
        tap_count: u8,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if !node_can_receive_activation(tree, node_key) {
            return Ok(Vec::new());
        }
        let Some((node, bounds)) = find_node_with_bounds_by_key(tree, node_key) else {
            return Ok(Vec::new());
        };
        if !node_has_handler(node, event_name) {
            return Ok(Vec::new());
        }
        let event = add_event_fields(
            self.build_click_event_for(tree, node_key, Some(node), bounds, point.0, point.1),
            serde_json::json!({
                "type": event_name,
                "touch": { "id": id, "x": point.0, "y": point.1 },
                "duration": duration.as_secs_f32(),
                "tap_count": tap_count,
                "synthesized": true,
            }),
        );
        self.call_resolved_node_handler(node, event_name, &[event])
    }

    fn dispatch_synthesized_touch_click(
        &mut self,
        tree: &WidgetNode,
        node_key: &str,
        point: (f32, f32),
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if !node_can_receive_activation(tree, node_key) {
            return Ok(Vec::new());
        }
        let Some((node, bounds)) = find_node_with_bounds_by_key(tree, node_key) else {
            return Ok(Vec::new());
        };
        let event = add_event_fields(
            self.build_click_event_for(tree, node_key, Some(node), bounds, point.0, point.1),
            serde_json::json!({ "synthesized_from": "touch" }),
        );
        if node_is_source(
            node,
            &[
                "menu-item",
                "command-item",
                "preference-row",
                "tab",
                "list-item",
            ],
        ) {
            self.dispatch_resolved_activation_handlers(tree, node_key, node, event)
        } else if node_has_handler(node, "click") {
            self.call_resolved_node_handler(node, "click", &[event])
        } else {
            Ok(Vec::new())
        }
    }

    fn dispatch_touch_to_captured(
        &mut self,
        tree: &WidgetNode,
        event_name: &str,
        id: i32,
        point: (f32, f32),
        cancelled: bool,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(key) = self.touch_targets.get(&id).cloned() else {
            return Ok(Vec::new());
        };
        let Some((node, bounds)) = find_node_with_bounds_by_key(tree, &key) else {
            return Ok(Vec::new());
        };
        if !node_has_handler(node, event_name) {
            return Ok(Vec::new());
        }
        let event = add_event_fields(
            self.build_click_event_for(tree, &key, Some(node), bounds, point.0, point.1),
            serde_json::json!({
                "type": event_name,
                "touch": { "id": id, "x": point.0, "y": point.1 },
                "touches": self.touch_points_json(),
                "changed_touches": [{ "id": id, "x": point.0, "y": point.1 }],
                "cancelled": cancelled,
            }),
        );
        self.call_resolved_node_handler(node, event_name, &[event])
    }

    fn touch_points_json(&self) -> Vec<serde_json::Value> {
        let mut touches: Vec<(i32, (f32, f32))> = self
            .active_touches
            .iter()
            .map(|(id, point)| (*id, *point))
            .collect();
        touches.sort_by_key(|(id, _)| *id);
        touches
            .into_iter()
            .map(|(id, (x, y))| serde_json::json!({ "id": id, "x": x, "y": y }))
            .collect()
    }

    pub(super) fn slider_behavior_state(
        &self,
        tree: &WidgetNode,
        slider_key: &str,
    ) -> Option<mesh_core_interaction::SliderState> {
        let node = find_node_by_key(tree, slider_key)?;
        let min = node
            .attributes
            .get(Prop::Min)
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(0.0);
        let max = node
            .attributes
            .get(Prop::Max)
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(100.0);
        if max <= min {
            return None;
        }

        let current = self
            .slider_value(tree, slider_key)
            .map(f64::from)
            .unwrap_or(min)
            .clamp(min, max);
        let step = node
            .attributes
            .get(Prop::Step)
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| *value > 0.0)
            .unwrap_or_else(|| ((max - min) / 20.0).max(0.01));
        let vertical = node
            .attributes
            .get(Prop::Orient)
            .is_some_and(|v| v == "vertical");
        Some(mesh_core_interaction::SliderState {
            value: current,
            min,
            max,
            step,
            vertical,
        })
    }
}

fn ancestor_source_target(
    tree: &WidgetNode,
    key: &str,
    source_tags: &[&str],
) -> Option<(String, NodeId)> {
    let path = key_path(tree, key)?;
    path.into_iter().rev().skip(1).find_map(|candidate| {
        find_node_by_key(tree, candidate)
            .filter(|node| node_is_source(node, source_tags))
            .map(|node| (candidate.to_owned(), node.id))
    })
}

fn sibling_source_key(
    tree: &WidgetNode,
    key: &str,
    source_tags: &[&str],
    step: mesh_core_interaction::RovingStep,
) -> Option<String> {
    let path = key_path(tree, key)?;
    let parent_key = path.iter().rev().nth(1)?;
    let siblings = find_node_by_key(tree, parent_key)?;
    let candidates: Vec<&str> = siblings
        .children
        .iter()
        .filter(|child| {
            node_is_source(child, source_tags)
                && child.mesh_key().is_some_and(|key| {
                    node_can_receive_interaction(tree, key, InteractionTarget::Focus)
                })
        })
        .filter_map(WidgetNode::mesh_key)
        .collect();
    let index = candidates.iter().position(|candidate| *candidate == key)?;
    let next_index = step.wrapped_index(index, candidates.len())?;
    candidates
        .get(next_index)
        .map(|candidate| (*candidate).to_owned())
}

fn rove_aria_menu_focus(
    tree: &WidgetNode,
    key: &str,
    step: mesh_core_interaction::RovingStep,
) -> Option<String> {
    let path = key_path(tree, key)?;
    let menu = path.iter().rev().skip(1).find_map(|candidate| {
        find_node_by_key(tree, candidate).filter(|node| {
            node.attributes
                .get(Prop::Role)
                .is_some_and(|role| role == "menu")
        })
    })?;
    let mut candidates = Vec::new();
    collect_aria_menu_item_keys(tree, menu, &mut candidates);
    let index = candidates.iter().position(|candidate| *candidate == key)?;
    let next_index = step.wrapped_index(index, candidates.len())?;
    candidates
        .get(next_index)
        .map(|candidate| (*candidate).to_owned())
}

fn collect_aria_menu_item_keys<'a>(
    tree: &WidgetNode,
    node: &'a WidgetNode,
    keys: &mut Vec<&'a str>,
) {
    let is_menu_item = node
        .attributes
        .get(Prop::Role)
        .is_some_and(|role| role.starts_with("menuitem"));
    if is_menu_item
        && node
            .mesh_key()
            .is_some_and(|key| node_can_receive_interaction(tree, key, InteractionTarget::Focus))
        && let Some(key) = node.mesh_key()
    {
        keys.push(key);
    }
    for child in &node.children {
        collect_aria_menu_item_keys(tree, child, keys);
    }
}

fn descendant_source_node_ids(
    tree: &WidgetNode,
    root_key: &str,
    source_tags: &[&str],
) -> Vec<NodeId> {
    let mut node_ids = Vec::new();
    if let Some(root) = find_node_by_key(tree, root_key) {
        collect_descendant_source_node_ids(root, source_tags, &mut node_ids);
    }
    node_ids
}

fn collect_descendant_source_node_ids(
    node: &WidgetNode,
    source_tags: &[&str],
    node_ids: &mut Vec<NodeId>,
) {
    if node_is_source(node, source_tags) {
        node_ids.push(node.id);
    }
    for child in &node.children {
        collect_descendant_source_node_ids(child, source_tags, node_ids);
    }
}

fn key_path<'a>(tree: &'a WidgetNode, key: &str) -> Option<Vec<&'a str>> {
    let mut path = Vec::new();
    if collect_key_path(tree, key, &mut path) {
        Some(path)
    } else {
        None
    }
}

fn collect_key_path<'a>(node: &'a WidgetNode, key: &str, path: &mut Vec<&'a str>) -> bool {
    if let Some(node_key) = node.mesh_key() {
        path.push(node_key);
        if node_key == key {
            return true;
        }
    }
    for child in &node.children {
        if collect_key_path(child, key, path) {
            return true;
        }
    }
    if node.has_mesh_key() {
        path.pop();
    }
    false
}

fn is_under_exiting_class(tree: &WidgetNode, key: &str) -> bool {
    fn walk(node: &WidgetNode, key: &str, exiting: bool) -> Option<bool> {
        let exiting = exiting
            || node
                .attributes
                .get(Prop::Class)
                .is_some_and(|classes| classes.split_ascii_whitespace().any(|c| c == "mesh-surface-exiting"));
        if node.mesh_key() == Some(key) {
            return Some(exiting);
        }
        for child in &node.children {
            if let Some(found) = walk(child, key, exiting) {
                return Some(found);
            }
        }
        None
    }
    walk(tree, key, false).unwrap_or(false)
}

/// Fused press-path lookup: returns the click-target key alongside the
/// focusable-at-point key, from one `find_focusable_at` walk rather than the
/// two a separate focus-target lookup would cost on every press.
#[cfg(test)]
pub(in crate::component) fn pointer_event_target_with_focus(
    tree: &WidgetNode,
    x: f32,
    y: f32,
) -> (Option<String>, Option<String>) {
    let focusable = mesh_core_interaction::find_focusable_at(tree, x, y);
    let target = focusable.clone().or_else(|| {
        find_node_path_at(tree, x, y).and_then(|path| {
            path.into_iter()
                .rev()
                .find(|key| find_event_handler(tree, key, "click").is_some())
        })
    });
    (target, focusable)
}

pub(in crate::component) fn captured_release_key(
    tree: &WidgetNode,
    pointer_down_key: Option<&str>,
    pointer_down_bounds: Option<(f32, f32, f32, f32)>,
    x: f32,
    y: f32,
) -> Option<String> {
    let down_key = pointer_down_key?;
    if !node_can_receive_activation(tree, down_key) {
        return None;
    }
    if pointer_down_bounds.is_some_and(|bounds| super::point_in_bounds(x, y, bounds)) {
        return Some(down_key.to_owned());
    }
    let release_key = pointer_press_hit(tree, x, y)
        .target
        .map(|target| target.key.to_owned());
    (release_key.as_deref() == Some(down_key)).then(|| down_key.to_owned())
}

#[cfg(test)]
mod navigation_performance_tests {
    use super::{ancestor_source_target, key_path, rove_aria_menu_focus, sibling_source_key};
    use mesh_core_interaction::RovingStep;
    use mesh_core_elements::Prop;
    use mesh_core_elements::WidgetNode;

    fn deep_keyed_tree(depth: usize) -> (WidgetNode, String) {
        let mut leaf = WidgetNode::new("menu-item");
        let leaf_key = format!("root/{}", depth - 1);
        leaf.set_mesh_key(leaf_key.clone());
        for index in (0..depth - 1).rev() {
            let mut parent = WidgetNode::new("column");
            parent.set_mesh_key(format!("root/{index}"));
            parent.children.push(leaf);
            leaf = parent;
        }
        (leaf, leaf_key)
    }

    #[test]
    fn borrowed_key_path_preserves_root_to_leaf_order() {
        let (tree, leaf_key) = deep_keyed_tree(4);

        assert_eq!(
            key_path(&tree, &leaf_key),
            Some(vec!["root/0", "root/1", "root/2", "root/3"])
        );
    }

    #[test]
    fn borrowed_navigation_keys_preserve_ancestor_sibling_and_menu_results() {
        fn keyed_node(tag: &str, key: &str) -> WidgetNode {
            let mut node = WidgetNode::new(tag);
            node.set_mesh_key(key);
            node.layout.width = 100.0;
            node.layout.height = 20.0;
            node
        }

        let mut root = keyed_node("column", "root");
        let mut select = keyed_node("input", "root/select");
        select
            .attributes
            .insert(Prop::DataMeshElement, "select".into());
        for key in ["root/select/first", "root/select/second"] {
            let mut option = keyed_node("input", key);
            option
                .attributes
                .insert(Prop::DataMeshElement, "option".into());
            select.children.push(option);
        }

        let mut menu = keyed_node("column", "root/menu");
        menu.attributes.insert(Prop::Role, "menu".into());
        for key in ["root/menu/first", "root/menu/second"] {
            let mut item = keyed_node("row", key);
            item.attributes.insert(Prop::Role, "menuitem".into());
            menu.children.push(item);
        }
        root.children.extend([select, menu]);

        let (ancestor_key, ancestor_id) =
            ancestor_source_target(&root, "root/select/second", &["select"]).unwrap();
        assert_eq!(ancestor_key, "root/select");
        assert_eq!(ancestor_id, root.children[0].id);
        assert_eq!(
            sibling_source_key(&root, "root/select/first", &["option"], RovingStep::Next).as_deref(),
            Some("root/select/second")
        );
        assert_eq!(
            rove_aria_menu_focus(&root, "root/menu/first", RovingStep::Next).as_deref(),
            Some("root/menu/second")
        );
    }
}

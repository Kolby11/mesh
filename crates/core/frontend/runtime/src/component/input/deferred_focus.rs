use super::super::*;
use std::time::{Duration, Instant};

/// How long keys wait for a deferred script focus before they go to whatever
/// holds focus. A frame that reveals the target normally lands well inside it.
const DEFERRED_FOCUS_TIMEOUT: Duration = Duration::from_millis(300);
/// Keys held beyond this many are dispatched without waiting.
const MAX_DEFERRED_INPUTS: usize = 64;

/// A script's `refs.<name>:focus()` whose element is not focusable in the
/// retained tree yet, typically one its own handler has just unhidden. Keys
/// typed until the next frame reveals it are held and replayed to it in
/// order, so text typed straight after the action that opened a field lands
/// in that field.
#[derive(Debug)]
pub(in crate::component) struct DeferredScriptFocus {
    ref_name: String,
    requested_at: Instant,
    pub(in crate::component) awaiting_frame: bool,
    inputs: Vec<ComponentInput>,
    /// The request came from a key press handler. That key was a command,
    /// so the text the compositor sends for it right after is not typed into
    /// the field.
    command_text: bool,
}

fn is_keyboard_input(input: &ComponentInput) -> bool {
    matches!(
        input,
        ComponentInput::KeyPressed { .. }
            | ComponentInput::KeyReleased { .. }
            | ComponentInput::Char { .. }
            | ComponentInput::TextInput { .. }
            | ComponentInput::TextDelete { .. }
            | ComponentInput::TextInputEdit { .. }
    )
}

impl FrontendSurfaceComponent {
    /// Defer a script focus request the retained tree cannot satisfy yet.
    /// Returns false when no frame is pending that could reveal the target.
    pub(in crate::component) fn defer_script_focus(&mut self, ref_name: &str) -> bool {
        let frame_pending = self.dirty
            || self.style_only_dirty
            || !self.dirty_types.is_empty()
            || self.last_tree.is_none();
        if !frame_pending {
            return false;
        }
        let command_text = self.dispatching_key_press;
        self.deferred_script_focus = Some(DeferredScriptFocus {
            ref_name: ref_name.to_owned(),
            requested_at: mesh_core_scripting::clock::now(),
            awaiting_frame: true,
            inputs: Vec::new(),
            command_text,
        });
        true
    }

    /// Hold a keyboard input while a deferred focus waits for its frame.
    /// Returns the input back when it should be dispatched now.
    pub(in crate::component) fn hold_input_for_deferred_focus(
        &mut self,
        input: ComponentInput,
    ) -> Option<ComponentInput> {
        let Some(deferred) = self.deferred_script_focus.as_mut() else {
            return Some(input);
        };
        if !is_keyboard_input(&input) || deferred.inputs.len() >= MAX_DEFERRED_INPUTS {
            return Some(input);
        }
        match input {
            ComponentInput::Char { .. } | ComponentInput::TextInput { .. }
                if deferred.command_text =>
            {
                deferred.command_text = false;
                return None;
            }
            ComponentInput::KeyPressed { .. } => deferred.command_text = false,
            _ => {}
        }
        deferred.inputs.push(input);
        None
    }

    pub(in crate::component) fn deferred_script_focus_frame_painted(&mut self) {
        if let Some(deferred) = self.deferred_script_focus.as_mut() {
            deferred.awaiting_frame = false;
        }
    }

    pub(in crate::component) fn deferred_script_focus_deadline(&self) -> Option<Instant> {
        let deferred = self.deferred_script_focus.as_ref()?;
        Some(if deferred.awaiting_frame {
            deferred.requested_at + DEFERRED_FOCUS_TIMEOUT
        } else {
            deferred.requested_at
        })
    }

    /// Once a frame has revealed the target, or the wait timed out, focus it
    /// when it can take focus and replay the held keys in order.
    pub(in crate::component) fn settle_deferred_script_focus(
        &mut self,
        now: Instant,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(deferred) = self.deferred_script_focus.as_ref() else {
            return Ok(Vec::new());
        };
        if deferred.awaiting_frame && now < deferred.requested_at + DEFERRED_FOCUS_TIMEOUT {
            return Ok(Vec::new());
        }
        let deferred = self
            .deferred_script_focus
            .take()
            .expect("checked above");
        let Some(tree) = self.last_tree.take() else {
            return Ok(Vec::new());
        };
        let key = crate::component::interaction_state::resolve_ref_target_key(
            &self.ref_node_keys.borrow(),
            &deferred.ref_name,
        )
        .cloned();
        let held = self.begin_held_tree_dispatch();
        let mut result = Ok(Vec::new());
        if let Some(key) = key
            && node_can_receive_interaction(&tree, &key, InteractionTarget::Focus)
        {
            result = self.set_focus_target(&tree, Some(key.clone()), true);
            if result.is_ok() {
                self.reveal_keyboard_focus(&tree, &key);
            }
        }
        for input in deferred.inputs {
            let Ok(requests) = result.as_mut() else {
                break;
            };
            match self.handle_component_input_with_tree(&tree, input) {
                Ok(more) => requests.extend(more),
                Err(error) => result = Err(error),
            }
        }
        self.last_tree = Some(tree);
        self.end_held_tree_dispatch(held);
        let mut requests = result?;
        requests.extend(self.apply_element_actions()?);
        Ok(requests)
    }
}

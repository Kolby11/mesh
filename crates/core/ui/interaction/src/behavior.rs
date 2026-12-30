//! Per-element keyboard interaction behaviors keyed by [`ElementKind`].
//!
//! Each handler is pure and allocation-light: caret/selection navigation and
//! slider stepping allocate nothing; text mutations allocate only the updated
//! string.

use std::ops::Range;

use mesh_core_elements::ElementKind;
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

mod control;
pub use control::{ControlAction, ControlState, KeyPhase, MenuAction, MenuState, RovingStep};

/// Keyboard input passed to per-element behavior handlers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyInput<'a> {
    pub key: &'a str,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
}

impl<'a> KeyInput<'a> {
    pub const fn new(key: &'a str) -> Self {
        Self {
            key,
            ctrl: false,
            shift: false,
            alt: false,
            meta: false,
        }
    }

    pub const fn with_ctrl(mut self) -> Self {
        self.ctrl = true;
        self
    }

    pub const fn with_shift(mut self) -> Self {
        self.shift = true;
        self
    }

    pub const fn with_alt(mut self) -> Self {
        self.alt = true;
        self
    }

    pub const fn with_meta(mut self) -> Self {
        self.meta = true;
        self
    }
}

/// Snapshot of a text input's editable state, with UTF-8 byte offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputState<'a> {
    pub value: &'a str,
    pub cursor_byte: usize,
    pub selection_anchor_byte: Option<usize>,
}

impl<'a> InputState<'a> {
    /// Active non-empty selection byte range clamped to valid UTF-8 char
    /// boundaries, or `None` when collapsed.
    pub fn selection_range(&self) -> Option<Range<usize>> {
        let cursor = clamp_char_boundary(self.value, self.cursor_byte);
        let anchor = self
            .selection_anchor_byte
            .map(|anchor| clamp_char_boundary(self.value, anchor))
            .filter(|&anchor| anchor != cursor)?;
        Some(anchor.min(cursor)..anchor.max(cursor))
    }
}

/// Outcome of an input key action or text insertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputEdit {
    /// Updated text value when the edit modified text, or `None` for pure
    /// caret/selection moves.
    pub value: Option<String>,
    /// New caret UTF-8 byte offset, always on a valid char boundary.
    pub cursor_byte: usize,
    /// Selection anchor UTF-8 byte offset when a non-empty selection is active.
    pub selection_anchor_byte: Option<usize>,
}

impl InputEdit {
    pub fn text_changed(&self) -> bool {
        self.value.is_some()
    }

    pub fn selection_range(&self) -> Option<Range<usize>> {
        let anchor = self.selection_anchor_byte?;
        (anchor != self.cursor_byte).then(|| anchor.min(self.cursor_byte)..anchor.max(self.cursor_byte))
    }
}

/// Snapshot of a slider's value, bounds, step, and orientation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliderState {
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub vertical: bool,
}

/// Typed keyboard behavior handler stored in [`ELEMENT_BEHAVIOR_TABLE`].
#[derive(Debug, Clone, Copy)]
pub enum ElementKeyBehavior {
    Input(fn(InputState<'_>, KeyInput<'_>) -> Option<InputEdit>),
    Slider(fn(SliderState, KeyInput<'_>) -> Option<f64>),
    Control(fn(ControlState<'_>, KeyInput<'_>) -> Option<ControlAction>),
    Menu(fn(MenuState, KeyInput<'_>) -> Option<MenuAction>),
}

/// One row in the static per-[`ElementKind`] keyboard behavior table.
#[derive(Debug, Clone, Copy)]
pub struct ElementBehaviorEntry {
    pub kind: ElementKind,
    pub on_key: ElementKeyBehavior,
}

/// State envelope for dynamic dispatch through [`dispatch_element_key`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ElementBehaviorState<'a> {
    Input(InputState<'a>),
    Slider(SliderState),
    Control(ControlState<'a>),
    Menu(MenuState),
}

/// Action envelope returned by [`dispatch_element_key`].
#[derive(Debug, Clone, PartialEq)]
pub enum ElementBehaviorAction {
    Input(InputEdit),
    SliderValue(f64),
    Control(ControlAction),
    Menu(MenuAction),
}

const fn control_entry(
    kind: ElementKind,
    handler: fn(ControlState<'_>, KeyInput<'_>) -> Option<ControlAction>,
) -> ElementBehaviorEntry {
    ElementBehaviorEntry {
        kind,
        on_key: ElementKeyBehavior::Control(handler),
    }
}

/// Static per-[`ElementKind`] keyboard behavior table.
pub const ELEMENT_BEHAVIOR_TABLE: &[ElementBehaviorEntry] = &[
    ElementBehaviorEntry {
        kind: ElementKind::Input,
        on_key: ElementKeyBehavior::Input(handle_input_key),
    },
    ElementBehaviorEntry {
        kind: ElementKind::TextArea,
        on_key: ElementKeyBehavior::Input(handle_input_key),
    },
    ElementBehaviorEntry {
        kind: ElementKind::Search,
        on_key: ElementKeyBehavior::Input(handle_input_key),
    },
    ElementBehaviorEntry {
        kind: ElementKind::Password,
        on_key: ElementKeyBehavior::Input(handle_input_key),
    },
    ElementBehaviorEntry {
        kind: ElementKind::NumberInput,
        on_key: ElementKeyBehavior::Input(handle_input_key),
    },
    ElementBehaviorEntry {
        kind: ElementKind::Stepper,
        on_key: ElementKeyBehavior::Input(handle_input_key),
    },
    ElementBehaviorEntry {
        kind: ElementKind::TextInput,
        on_key: ElementKeyBehavior::Input(handle_input_key),
    },
    ElementBehaviorEntry {
        kind: ElementKind::PasswordInput,
        on_key: ElementKeyBehavior::Input(handle_input_key),
    },
    ElementBehaviorEntry {
        kind: ElementKind::SearchInput,
        on_key: ElementKeyBehavior::Input(handle_input_key),
    },
    ElementBehaviorEntry {
        kind: ElementKind::EmailInput,
        on_key: ElementKeyBehavior::Input(handle_input_key),
    },
    ElementBehaviorEntry {
        kind: ElementKind::UrlInput,
        on_key: ElementKeyBehavior::Input(handle_input_key),
    },
    ElementBehaviorEntry {
        kind: ElementKind::Slider,
        on_key: ElementKeyBehavior::Slider(handle_slider_key),
    },
    control_entry(ElementKind::Button, control::button),
    control_entry(ElementKind::IconButton, control::button),
    control_entry(ElementKind::ToggleButton, control::button),
    control_entry(ElementKind::CommandButton, control::button),
    control_entry(ElementKind::LinkButton, control::button),
    control_entry(ElementKind::Shape, control::button),
    control_entry(ElementKind::Checkbox, control::choice),
    control_entry(ElementKind::Switch, control::choice),
    control_entry(ElementKind::Radio, control::choice),
    control_entry(ElementKind::Option, control::option),
    control_entry(ElementKind::Tab, control::tab),
    control_entry(ElementKind::ListItem, control::item),
    control_entry(ElementKind::MenuItem, control::menu_item),
    control_entry(ElementKind::CommandItem, control::menu_item),
    control_entry(ElementKind::PreferenceRow, control::menu_item),
    ElementBehaviorEntry {
        kind: ElementKind::Menu,
        on_key: ElementKeyBehavior::Menu(control::menu),
    },
];

/// Look up the static keyboard behavior registered for `kind`.
pub fn element_behavior(kind: ElementKind) -> Option<&'static ElementBehaviorEntry> {
    ELEMENT_BEHAVIOR_TABLE
        .iter()
        .find(|entry| entry.kind == kind)
}

/// Dispatch a key event through [`ELEMENT_BEHAVIOR_TABLE`] for `kind`.
/// Returns `None` when `kind` has no matching behavior entry, the state variant
/// does not match the entry, or the key is not handled by that element.
pub fn dispatch_element_key(
    kind: ElementKind,
    state: ElementBehaviorState<'_>,
    input: KeyInput<'_>,
) -> Option<ElementBehaviorAction> {
    let entry = element_behavior(kind)?;
    match (entry.on_key, state) {
        (ElementKeyBehavior::Input(handler), ElementBehaviorState::Input(input_state)) => {
            handler(input_state, input).map(ElementBehaviorAction::Input)
        }
        (ElementKeyBehavior::Slider(handler), ElementBehaviorState::Slider(slider_state)) => {
            handler(slider_state, input).map(ElementBehaviorAction::SliderValue)
        }
        (ElementKeyBehavior::Control(handler), ElementBehaviorState::Control(control)) => {
            handler(control, input).map(ElementBehaviorAction::Control)
        }
        (ElementKeyBehavior::Menu(handler), ElementBehaviorState::Menu(menu)) => {
            handler(menu, input).map(ElementBehaviorAction::Menu)
        }
        _ => None,
    }
}

/// Handle navigation, selection, and deletion keys for a text input.
///
/// The caret moves and deletes by extended grapheme cluster, so it never
/// rests inside an emoji sequence or between a letter and its combining mark.
///
/// Returns `None` for keys not owned by the input (such as `Tab`, `Escape`,
/// `Enter`, or `Alt`/`Meta`-modified chords).
pub fn handle_input_key(state: InputState<'_>, input: KeyInput<'_>) -> Option<InputEdit> {
    if input.alt || input.meta {
        return None;
    }

    let value = state.value;
    let cursor = clamp_char_boundary(value, state.cursor_byte);
    let anchor = state
        .selection_anchor_byte
        .map(|a| clamp_char_boundary(value, a))
        .filter(|&a| a != cursor);
    let selection = anchor.map(|a| a.min(cursor)..a.max(cursor));

    if input.ctrl && !input.shift && input.key.eq_ignore_ascii_case("a") {
        let len = value.len();
        return Some(InputEdit {
            value: None,
            cursor_byte: len,
            selection_anchor_byte: (len > 0).then_some(0),
        });
    }

    match input.key {
        "ArrowLeft" => {
            let next_cursor = if !input.shift && !input.ctrl {
                if let Some(range) = selection {
                    range.start
                } else {
                    prev_char_boundary(value, cursor)
                }
            } else if input.ctrl {
                prev_word_boundary(value, cursor)
            } else {
                prev_char_boundary(value, cursor)
            };
            Some(caret_move(cursor, anchor, next_cursor, input.shift))
        }
        "ArrowRight" => {
            let next_cursor = if !input.shift && !input.ctrl {
                if let Some(range) = selection {
                    range.end
                } else {
                    next_char_boundary(value, cursor)
                }
            } else if input.ctrl {
                next_word_boundary(value, cursor)
            } else {
                next_char_boundary(value, cursor)
            };
            Some(caret_move(cursor, anchor, next_cursor, input.shift))
        }
        "Home" => Some(caret_move(cursor, anchor, 0, input.shift)),
        "End" => Some(caret_move(cursor, anchor, value.len(), input.shift)),
        "Backspace" => {
            let delete_range = match selection {
                Some(range) => range,
                None => {
                    let start = if input.ctrl {
                        prev_word_boundary(value, cursor)
                    } else {
                        prev_char_boundary(value, cursor)
                    };
                    start..cursor
                }
            };
            Some(delete_byte_range(value, delete_range))
        }
        "Delete" => {
            let delete_range = match selection {
                Some(range) => range,
                None => {
                    let end = if input.ctrl {
                        next_word_boundary(value, cursor)
                    } else {
                        next_char_boundary(value, cursor)
                    };
                    cursor..end
                }
            };
            Some(delete_byte_range(value, delete_range))
        }
        _ => None,
    }
}

/// Insert `text` into `state`, replacing any active selection and advancing the
/// cursor to the end of the inserted text.
pub fn apply_text_insert(state: InputState<'_>, text: &str) -> InputEdit {
    let value = state.value;
    let cursor = clamp_char_boundary(value, state.cursor_byte);
    let range = state.selection_range().unwrap_or(cursor..cursor);

    if text.is_empty() && range.is_empty() {
        return InputEdit {
            value: None,
            cursor_byte: cursor,
            selection_anchor_byte: None,
        };
    }

    let mut updated = String::with_capacity(value.len() - (range.end - range.start) + text.len());
    updated.push_str(&value[..range.start]);
    updated.push_str(text);
    updated.push_str(&value[range.end..]);

    InputEdit {
        value: Some(updated),
        cursor_byte: range.start + text.len(),
        selection_anchor_byte: None,
    }
}

/// Byte offsets where a caret may rest in `value`: every extended grapheme
/// cluster boundary, from `0` to `value.len()` inclusive, in order.
pub fn caret_stops(value: &str) -> Vec<usize> {
    value
        .grapheme_indices(true)
        .map(|(index, _)| index)
        .chain([value.len()])
        .collect()
}

/// Handle keyboard adjustments for a slider using standard WAI-ARIA bindings.
///
/// Both horizontal and vertical sliders follow the WAI-ARIA slider pattern and
/// MESH's pointer convention (vertical top = `max`, bottom = `min`):
/// `ArrowRight`/`ArrowUp` step upward, `ArrowLeft`/`ArrowDown` step downward,
/// `Home`/`End` jump to `min`/`max`, and `PageUp`/`PageDown` move by a large
/// step of `(step * 10.0).max((max - min) * 0.1)`.
pub fn handle_slider_key(state: SliderState, input: KeyInput<'_>) -> Option<f64> {
    if input.ctrl || input.alt || input.meta {
        return None;
    }
    let (min, max, current, step) = normalize_slider_params(state)?;
    let _ = state.vertical;

    match input.key {
        "ArrowRight" | "ArrowUp" => Some(step_slider_value(current, step, min, max, step)),
        "ArrowLeft" | "ArrowDown" => Some(step_slider_value(current, -step, min, max, step)),
        "Home" => Some(min),
        "End" => Some(max),
        "PageUp" => {
            let large = slider_large_step(min, max, step);
            Some(step_slider_value(current, large, min, max, step))
        }
        "PageDown" => {
            let large = slider_large_step(min, max, step);
            Some(step_slider_value(current, -large, min, max, step))
        }
        _ => None,
    }
}

/// Like [`handle_slider_key`], using caller-supplied increment/decrement key
/// lists from `shell.keyboard.slider_decrement_keys` / `slider_increment_keys`
/// alongside `Home`, `End`, `PageUp`, and `PageDown`.
pub fn handle_slider_key_with_bindings(
    state: SliderState,
    input: KeyInput<'_>,
    decrement_keys: &[String],
    increment_keys: &[String],
) -> Option<f64> {
    if input.ctrl || input.alt || input.meta {
        return None;
    }
    let (min, max, current, step) = normalize_slider_params(state)?;
    let _ = state.vertical;

    if key_matches_any_binding(input.key, decrement_keys) {
        return Some(step_slider_value(current, -step, min, max, step));
    }
    if key_matches_any_binding(input.key, increment_keys) {
        return Some(step_slider_value(current, step, min, max, step));
    }

    match input.key {
        "Home" => Some(min),
        "End" => Some(max),
        "PageUp" => {
            let large = slider_large_step(min, max, step);
            Some(step_slider_value(current, large, min, max, step))
        }
        "PageDown" => {
            let large = slider_large_step(min, max, step);
            Some(step_slider_value(current, -large, min, max, step))
        }
        _ => None,
    }
}

fn normalize_slider_params(state: SliderState) -> Option<(f64, f64, f64, f64)> {
    if !state.min.is_finite() || !state.max.is_finite() || state.max <= state.min {
        return None;
    }
    let current = if state.value.is_finite() {
        state.value.clamp(state.min, state.max)
    } else {
        state.min
    };
    let step = if state.step.is_finite() && state.step > 0.0 {
        state.step
    } else {
        ((state.max - state.min) / 20.0).max(0.01)
    };
    Some((state.min, state.max, current, step))
}

fn slider_large_step(min: f64, max: f64, step: f64) -> f64 {
    (step * 10.0).max((max - min) * 0.1)
}

fn step_slider_value(current: f64, delta: f64, min: f64, max: f64, step: f64) -> f64 {
    let raw_next = current + delta;
    if raw_next <= min {
        return min;
    }
    if raw_next >= max {
        return max;
    }
    (((raw_next - min) / step).round() * step + min).clamp(min, max)
}

/// Match a configured key name, accepting a literal space for `Space`.
pub fn key_matches_binding(key: &str, binding: &str) -> bool {
    let name = |value| if value == " " { "Space" } else { value };
    let (key, binding) = (name(key), name(binding));
    key.eq_ignore_ascii_case(binding)
        || ((!key.is_ascii() || !binding.is_ascii()) && key.to_lowercase() == binding.to_lowercase())
}

pub fn key_matches_any_binding(key: &str, bindings: &[String]) -> bool {
    bindings.iter().any(|binding| key_matches_binding(key, binding))
}

fn caret_move(
    previous_cursor: usize,
    previous_anchor: Option<usize>,
    next_cursor: usize,
    extend_selection: bool,
) -> InputEdit {
    let selection_anchor_byte = if extend_selection {
        let anchor = previous_anchor.unwrap_or(previous_cursor);
        (anchor != next_cursor).then_some(anchor)
    } else {
        None
    };
    InputEdit {
        value: None,
        cursor_byte: next_cursor,
        selection_anchor_byte,
    }
}

fn delete_byte_range(value: &str, range: Range<usize>) -> InputEdit {
    if range.start >= range.end {
        return InputEdit {
            value: None,
            cursor_byte: range.start,
            selection_anchor_byte: None,
        };
    }
    let mut updated = String::with_capacity(value.len() - (range.end - range.start));
    updated.push_str(&value[..range.start]);
    updated.push_str(&value[range.end..]);
    InputEdit {
        value: Some(updated),
        cursor_byte: range.start,
        selection_anchor_byte: None,
    }
}

fn clamp_char_boundary(s: &str, byte: usize) -> usize {
    let mut idx = byte.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn prev_char_boundary(s: &str, byte: usize) -> usize {
    GraphemeCursor::new(byte, s.len(), true)
        .prev_boundary(s, 0)
        .ok()
        .flatten()
        .unwrap_or(0)
}

fn next_char_boundary(s: &str, byte: usize) -> usize {
    GraphemeCursor::new(byte, s.len(), true)
        .next_boundary(s, 0)
        .ok()
        .flatten()
        .unwrap_or(s.len())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Whitespace,
    Word,
    Punctuation,
}

/// A cluster takes the class of its base character, so a combining mark or
/// an emoji modifier never ends the word it belongs to.
fn cluster_class(cluster: &str) -> CharClass {
    match cluster.chars().next() {
        Some(ch) if ch.is_whitespace() => CharClass::Whitespace,
        Some(ch) if ch.is_alphanumeric() || ch == '_' => CharClass::Word,
        _ => CharClass::Punctuation,
    }
}

fn prev_word_boundary(s: &str, byte: usize) -> usize {
    let mut iter = s[..byte].grapheme_indices(true).rev().peekable();
    while iter
        .next_if(|(_, cluster)| cluster_class(cluster) == CharClass::Whitespace)
        .is_some()
    {}
    let Some((mut boundary, first)) = iter.next() else {
        return 0;
    };
    let target_class = cluster_class(first);
    for (idx, cluster) in iter {
        if cluster_class(cluster) == target_class {
            boundary = idx;
        } else {
            break;
        }
    }
    boundary
}

fn next_word_boundary(s: &str, byte: usize) -> usize {
    let mut iter = s[byte..].grapheme_indices(true).peekable();
    while iter
        .next_if(|(_, cluster)| cluster_class(cluster) == CharClass::Whitespace)
        .is_some()
    {}
    let Some((start_offset, first)) = iter.next() else {
        return s.len();
    };
    let target_class = cluster_class(first);
    let mut end_offset = start_offset + first.len();
    for (idx, cluster) in iter {
        if cluster_class(cluster) == target_class {
            end_offset = idx + cluster.len();
        } else {
            break;
        }
    }
    byte + end_offset
}

#[cfg(test)]
mod tests {
    #[test]
    fn key_names_match_printable_non_ascii_letters_case_insensitively() {
        assert!(super::key_matches_binding("Ž", "ž"));
        assert!(!super::key_matches_binding("Ž", "z"));
    }

    use super::*;

    fn state(value: &str, cursor_byte: usize, selection_anchor_byte: Option<usize>) -> InputState<'_> {
        InputState {
            value,
            cursor_byte,
            selection_anchor_byte,
        }
    }

    #[test]
    fn behavior_table_resolves_input_variants_and_slider() {
        for kind in [
            ElementKind::Input,
            ElementKind::TextArea,
            ElementKind::Search,
            ElementKind::Password,
            ElementKind::NumberInput,
            ElementKind::Stepper,
            ElementKind::TextInput,
            ElementKind::PasswordInput,
            ElementKind::SearchInput,
            ElementKind::EmailInput,
            ElementKind::UrlInput,
        ] {
            let entry = element_behavior(kind).expect("input kind registered");
            assert!(matches!(entry.on_key, ElementKeyBehavior::Input(_)));
        }
        assert!(matches!(
            element_behavior(ElementKind::Slider).map(|e| e.on_key),
            Some(ElementKeyBehavior::Slider(_))
        ));
        assert!(element_behavior(ElementKind::Box).is_none());

        let action = dispatch_element_key(
            ElementKind::SearchInput,
            ElementBehaviorState::Input(state("hello", 5, None)),
            KeyInput::new("ArrowLeft"),
        );
        assert_eq!(
            action,
            Some(ElementBehaviorAction::Input(InputEdit {
                value: None,
                cursor_byte: 4,
                selection_anchor_byte: None,
            }))
        );

        let slider_action = dispatch_element_key(
            ElementKind::Slider,
            ElementBehaviorState::Slider(SliderState {
                value: 20.0,
                min: 0.0,
                max: 100.0,
                step: 5.0,
                vertical: false,
            }),
            KeyInput::new("End"),
        );
        assert_eq!(slider_action, Some(ElementBehaviorAction::SliderValue(100.0)));
    }

    #[test]
    fn input_navigation_handles_utf8_multibyte_boundaries() {
        // 'a' (1) + 'é' (2) + '中' (3) + '🚀' (4) = 10 bytes
        let text = "aé中🚀";
        assert_eq!(text.len(), 10);

        let e1 = handle_input_key(state(text, 10, None), KeyInput::new("ArrowLeft")).unwrap();
        assert_eq!(e1.cursor_byte, 6);
        assert!(e1.value.is_none());

        let e2 = handle_input_key(state(text, 6, None), KeyInput::new("ArrowLeft")).unwrap();
        assert_eq!(e2.cursor_byte, 3);

        let e3 = handle_input_key(state(text, 3, None), KeyInput::new("ArrowLeft")).unwrap();
        assert_eq!(e3.cursor_byte, 1);

        let e4 = handle_input_key(state(text, 1, None), KeyInput::new("ArrowLeft")).unwrap();
        assert_eq!(e4.cursor_byte, 0);

        let e5 = handle_input_key(state(text, 0, None), KeyInput::new("ArrowRight")).unwrap();
        assert_eq!(e5.cursor_byte, 1);
        let e6 = handle_input_key(state(text, 1, None), KeyInput::new("ArrowRight")).unwrap();
        assert_eq!(e6.cursor_byte, 3);
        let e7 = handle_input_key(state(text, 3, None), KeyInput::new("ArrowRight")).unwrap();
        assert_eq!(e7.cursor_byte, 6);
        let e8 = handle_input_key(state(text, 6, None), KeyInput::new("ArrowRight")).unwrap();
        assert_eq!(e8.cursor_byte, 10);

        // Mid-scalar stale byte offset clamps safely instead of panicking.
        let clamped = handle_input_key(state(text, 8, None), KeyInput::new("Backspace")).unwrap();
        assert_eq!(clamped.value.as_deref(), Some("aé🚀"));
        assert_eq!(clamped.cursor_byte, 3);
    }

    #[test]
    fn input_word_navigation_and_word_deletion() {
        let text = "café   foo_bar::baz";
        let end = text.len();

        let w1 = handle_input_key(
            state(text, end, None),
            KeyInput::new("ArrowLeft").with_ctrl(),
        )
        .unwrap();
        assert_eq!(&text[w1.cursor_byte..], "baz");

        let w2 = handle_input_key(
            state(text, w1.cursor_byte, None),
            KeyInput::new("ArrowLeft").with_ctrl(),
        )
        .unwrap();
        assert_eq!(&text[w2.cursor_byte..], "::baz");

        let w3 = handle_input_key(
            state(text, w2.cursor_byte, None),
            KeyInput::new("ArrowLeft").with_ctrl(),
        )
        .unwrap();
        assert_eq!(&text[w3.cursor_byte..], "foo_bar::baz");

        let w4 = handle_input_key(
            state(text, w3.cursor_byte, None),
            KeyInput::new("ArrowLeft").with_ctrl(),
        )
        .unwrap();
        assert_eq!(w4.cursor_byte, 0);

        // Forward word movement from 0.
        let f1 = handle_input_key(state(text, 0, None), KeyInput::new("ArrowRight").with_ctrl())
            .unwrap();
        assert_eq!(&text[..f1.cursor_byte], "café");

        let f2 = handle_input_key(
            state(text, f1.cursor_byte, None),
            KeyInput::new("ArrowRight").with_ctrl(),
        )
        .unwrap();
        assert_eq!(&text[..f2.cursor_byte], "café   foo_bar");

        // Ctrl+Backspace deletes previous word.
        let del_back = handle_input_key(
            state("hello world", 11, None),
            KeyInput::new("Backspace").with_ctrl(),
        )
        .unwrap();
        assert_eq!(del_back.value.as_deref(), Some("hello "));
        assert_eq!(del_back.cursor_byte, 6);

        // Ctrl+Delete deletes next word.
        let del_fwd = handle_input_key(
            state("hello world", 0, None),
            KeyInput::new("Delete").with_ctrl(),
        )
        .unwrap();
        assert_eq!(del_fwd.value.as_deref(), Some(" world"));
        assert_eq!(del_fwd.cursor_byte, 0);
    }

    #[test]
    fn input_selection_extend_collapse_select_all_and_replace() {
        let text = "hello café world";

        // Shift+ArrowRight sets anchor and extends.
        let s1 = handle_input_key(state(text, 6, None), KeyInput::new("ArrowRight").with_shift())
            .unwrap();
        assert_eq!(s1.selection_anchor_byte, Some(6));
        assert_eq!(s1.cursor_byte, 7);

        // Shift+Ctrl+ArrowRight extends to end of "café".
        let s2 = handle_input_key(
            state(text, s1.cursor_byte, s1.selection_anchor_byte),
            KeyInput::new("ArrowRight").with_ctrl().with_shift(),
        )
        .unwrap();
        assert_eq!(s2.selection_range(), Some(6..11));
        assert_eq!(&text[s2.selection_range().unwrap()], "café");

        // Non-shift ArrowLeft collapses to selection start; ArrowRight collapses to end.
        let col_left = handle_input_key(
            state(text, s2.cursor_byte, s2.selection_anchor_byte),
            KeyInput::new("ArrowLeft"),
        )
        .unwrap();
        assert_eq!(col_left.cursor_byte, 6);
        assert_eq!(col_left.selection_anchor_byte, None);

        let col_right = handle_input_key(
            state(text, s2.cursor_byte, s2.selection_anchor_byte),
            KeyInput::new("ArrowRight"),
        )
        .unwrap();
        assert_eq!(col_right.cursor_byte, 11);
        assert_eq!(col_right.selection_anchor_byte, None);

        // Shift+Home / Shift+End.
        let to_home =
            handle_input_key(state(text, 6, None), KeyInput::new("Home").with_shift()).unwrap();
        assert_eq!(to_home.selection_anchor_byte, Some(6));
        assert_eq!(to_home.cursor_byte, 0);

        let to_end =
            handle_input_key(state(text, 6, None), KeyInput::new("End").with_shift()).unwrap();
        assert_eq!(to_end.selection_anchor_byte, Some(6));
        assert_eq!(to_end.cursor_byte, text.len());

        // Ctrl+A selects all.
        let all = handle_input_key(state(text, 3, None), KeyInput::new("a").with_ctrl()).unwrap();
        assert_eq!(all.selection_anchor_byte, Some(0));
        assert_eq!(all.cursor_byte, text.len());

        // Backspace deletes active selection.
        let del_sel = handle_input_key(
            state(text, s2.cursor_byte, s2.selection_anchor_byte),
            KeyInput::new("Backspace"),
        )
        .unwrap();
        assert_eq!(del_sel.value.as_deref(), Some("hello  world"));
        assert_eq!(del_sel.cursor_byte, 6);
        assert_eq!(del_sel.selection_anchor_byte, None);

        // apply_text_insert replaces active selection and advances cursor.
        let replaced = apply_text_insert(
            state(text, s2.cursor_byte, s2.selection_anchor_byte),
            "tea",
        );
        assert_eq!(replaced.value.as_deref(), Some("hello tea world"));
        assert_eq!(replaced.cursor_byte, 9);
        assert_eq!(replaced.selection_anchor_byte, None);

        // apply_text_insert without selection inserts at cursor.
        let inserted = apply_text_insert(state("helo", 2, None), "l");
        assert_eq!(inserted.value.as_deref(), Some("hello"));
        assert_eq!(inserted.cursor_byte, 3);
    }

    #[test]
    fn caret_and_deletion_keep_grapheme_clusters_whole() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let flag = "\u{1F1F8}\u{1F1F0}";
        let accented = "e\u{301}";
        let thumbs = "\u{1F44D}\u{1F3FD}";
        for cluster in [family, flag, accented, thumbs, "\r\n"] {
            let text = format!("a{cluster}b");
            let after = 1 + cluster.len();

            let left = handle_input_key(state(&text, after, None), KeyInput::new("ArrowLeft"));
            assert_eq!(left.unwrap().cursor_byte, 1, "ArrowLeft over {cluster:?}");
            let right = handle_input_key(state(&text, 1, None), KeyInput::new("ArrowRight"));
            assert_eq!(right.unwrap().cursor_byte, after, "ArrowRight over {cluster:?}");

            let extended =
                handle_input_key(state(&text, 1, None), KeyInput::new("ArrowRight").with_shift())
                    .unwrap();
            assert_eq!(extended.selection_range(), Some(1..after));

            let backspace =
                handle_input_key(state(&text, after, None), KeyInput::new("Backspace")).unwrap();
            assert_eq!(backspace.value.as_deref(), Some("ab"), "Backspace over {cluster:?}");
            assert_eq!(backspace.cursor_byte, 1);
            let delete = handle_input_key(state(&text, 1, None), KeyInput::new("Delete")).unwrap();
            assert_eq!(delete.value.as_deref(), Some("ab"), "Delete over {cluster:?}");
        }

        // Two flags are two clusters, not one run of regional indicators.
        let flags = format!("{flag}{flag}");
        let left =
            handle_input_key(state(&flags, flags.len(), None), KeyInput::new("ArrowLeft")).unwrap();
        assert_eq!(left.cursor_byte, flag.len());
    }

    #[test]
    fn word_movement_does_not_stop_inside_a_word_with_combining_marks() {
        // "cafe" with a combining acute, a Devanagari word with a vowel sign
        // and virama, and Arabic with a vowel point.
        for word in ["cafe\u{301}s", "\u{928}\u{92E}\u{938}\u{94D}\u{924}\u{947}", "\u{643}\u{64E}\u{62A}\u{628}"] {
            let text = format!("one {word} two");
            let start = "one ".len();
            let end = start + word.len();

            let back =
                handle_input_key(state(&text, end, None), KeyInput::new("ArrowLeft").with_ctrl())
                    .unwrap();
            assert_eq!(back.cursor_byte, start, "Ctrl+ArrowLeft over {word:?}");
            let forward =
                handle_input_key(state(&text, start, None), KeyInput::new("ArrowRight").with_ctrl())
                    .unwrap();
            assert_eq!(forward.cursor_byte, end, "Ctrl+ArrowRight over {word:?}");

            let deleted =
                handle_input_key(state(&text, end, None), KeyInput::new("Backspace").with_ctrl())
                    .unwrap();
            assert_eq!(deleted.value.as_deref(), Some("one  two"));
        }
    }

    #[test]
    fn input_ignores_unhandled_keys_and_alt_meta_chords() {
        assert!(handle_input_key(state("abc", 1, None), KeyInput::new("Enter")).is_none());
        assert!(handle_input_key(state("abc", 1, None), KeyInput::new("Escape")).is_none());
        assert!(
            handle_input_key(state("abc", 1, None), KeyInput::new("ArrowLeft").with_alt())
                .is_none()
        );
        assert!(
            handle_input_key(state("abc", 1, None), KeyInput::new("a").with_meta()).is_none()
        );
    }

    #[test]
    fn slider_step_home_end_page_clamping_and_vertical() {
        let horizontal = SliderState {
            value: 25.0,
            min: 0.0,
            max: 100.0,
            step: 5.0,
            vertical: false,
        };
        assert_eq!(
            handle_slider_key(horizontal, KeyInput::new("ArrowRight")),
            Some(30.0)
        );
        assert_eq!(
            handle_slider_key(horizontal, KeyInput::new("ArrowUp")),
            Some(30.0)
        );
        assert_eq!(
            handle_slider_key(horizontal, KeyInput::new("ArrowLeft")),
            Some(20.0)
        );
        assert_eq!(
            handle_slider_key(horizontal, KeyInput::new("ArrowDown")),
            Some(20.0)
        );
        assert_eq!(handle_slider_key(horizontal, KeyInput::new("Home")), Some(0.0));
        assert_eq!(handle_slider_key(horizontal, KeyInput::new("End")), Some(100.0));
        // large step = max(5.0 * 10.0, 100.0 * 0.1) = 50.0
        assert_eq!(
            handle_slider_key(horizontal, KeyInput::new("PageUp")),
            Some(75.0)
        );
        assert_eq!(
            handle_slider_key(horizontal, KeyInput::new("PageDown")),
            Some(0.0)
        );

        // Small step uses 10% of range for PageUp/PageDown.
        let fine = SliderState {
            value: 50.0,
            min: 0.0,
            max: 100.0,
            step: 0.5,
            vertical: false,
        };
        assert_eq!(handle_slider_key(fine, KeyInput::new("PageUp")), Some(60.0));
        assert_eq!(handle_slider_key(fine, KeyInput::new("PageDown")), Some(40.0));

        // Vertical slider: ArrowUp increases toward max (top), ArrowDown decreases toward min (bottom).
        let vertical = SliderState {
            value: 40.0,
            min: 0.0,
            max: 100.0,
            step: 10.0,
            vertical: true,
        };
        assert_eq!(handle_slider_key(vertical, KeyInput::new("ArrowUp")), Some(50.0));
        assert_eq!(
            handle_slider_key(vertical, KeyInput::new("ArrowDown")),
            Some(30.0)
        );
        assert_eq!(handle_slider_key(vertical, KeyInput::new("Home")), Some(0.0));
        assert_eq!(handle_slider_key(vertical, KeyInput::new("End")), Some(100.0));

        // Non-divisible step still reaches exact max instead of snapping back down.
        let odd_step = SliderState {
            value: 98.0,
            min: 0.0,
            max: 100.0,
            step: 7.0,
            vertical: false,
        };
        assert_eq!(
            handle_slider_key(odd_step, KeyInput::new("ArrowRight")),
            Some(100.0)
        );

        // Invalid range or modified keys return None.
        let invalid = SliderState {
            value: 0.0,
            min: 10.0,
            max: 10.0,
            step: 1.0,
            vertical: false,
        };
        assert_eq!(handle_slider_key(invalid, KeyInput::new("ArrowRight")), None);
        assert_eq!(
            handle_slider_key(horizontal, KeyInput::new("ArrowRight").with_ctrl()),
            None
        );
    }
}

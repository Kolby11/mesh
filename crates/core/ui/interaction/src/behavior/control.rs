use super::{KeyInput, key_matches_any_binding};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyPhase {
    Press,
    Release,
    /// The matching press already activated this same control.
    ReleaseAfterActivation,
}

/// Bindings for the current focused, eligible control. The caller owns
/// press tracking because focus can move to another surface before release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlState<'a> {
    pub phase: KeyPhase,
    pub button_keys: &'a [String],
    pub toggle_keys: &'a [String],
    pub rtl: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlAction {
    ActivateButton,
    ConsumeRelease,
    ActivateChoice,
    ActivateItem,
    SelectTab(RovingStep),
    FocusSibling(RovingStep),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RovingStep {
    First,
    Last,
    Previous,
    Next,
}

impl RovingStep {
    /// Resolve within a list of eligible targets. Missing focus or an empty
    /// list has no destination.
    pub fn wrapped_index(self, index: usize, count: usize) -> Option<usize> {
        if index >= count {
            return None;
        }
        Some(match self {
            Self::First => 0,
            Self::Last => count - 1,
            Self::Previous => index.checked_sub(1).unwrap_or(count - 1),
            Self::Next => (index + 1) % count,
        })
    }
}

pub(super) fn button(state: ControlState<'_>, input: KeyInput<'_>) -> Option<ControlAction> {
    if state.phase == KeyPhase::ReleaseAfterActivation {
        return Some(ControlAction::ConsumeRelease);
    }
    key_matches_any_binding(input.key, state.button_keys).then_some(ControlAction::ActivateButton)
}

pub(super) fn choice(state: ControlState<'_>, input: KeyInput<'_>) -> Option<ControlAction> {
    (state.phase == KeyPhase::Release && key_matches_any_binding(input.key, state.toggle_keys))
        .then_some(ControlAction::ActivateChoice)
}

pub(super) fn item(state: ControlState<'_>, input: KeyInput<'_>) -> Option<ControlAction> {
    (state.phase == KeyPhase::Release && key_matches_any_binding(input.key, state.toggle_keys))
        .then_some(ControlAction::ActivateItem)
}

fn sibling(state: ControlState<'_>, input: KeyInput<'_>) -> Option<ControlAction> {
    match (state.phase, input.key) {
        (KeyPhase::Press, "ArrowUp") => Some(ControlAction::FocusSibling(RovingStep::Previous)),
        (KeyPhase::Press, "ArrowDown") => Some(ControlAction::FocusSibling(RovingStep::Next)),
        _ => None,
    }
}

pub(super) fn option(state: ControlState<'_>, input: KeyInput<'_>) -> Option<ControlAction> {
    choice(state, input).or_else(|| sibling(state, input))
}

pub(super) fn menu_item(state: ControlState<'_>, input: KeyInput<'_>) -> Option<ControlAction> {
    item(state, input).or_else(|| sibling(state, input))
}

pub(super) fn tab(state: ControlState<'_>, input: KeyInput<'_>) -> Option<ControlAction> {
    if state.phase != KeyPhase::Press {
        return item(state, input);
    }
    let step = match input.key {
        "Home" => RovingStep::First,
        "End" => RovingStep::Last,
        "ArrowUp" => RovingStep::Previous,
        "ArrowDown" => RovingStep::Next,
        "ArrowLeft" | "ArrowRight" if (input.key == "ArrowLeft") != state.rtl => {
            RovingStep::Previous
        }
        "ArrowLeft" | "ArrowRight" => RovingStep::Next,
        _ => return None,
    };
    Some(ControlAction::SelectTab(step))
}

/// A menu's eligible rows, including the current row. A wrapping layout
/// supplies the measured number of columns in its first row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuState {
    pub index: usize,
    pub count: usize,
    pub columns: Option<usize>,
    pub rtl: bool,
    pub has_submenu: bool,
    /// Whether this key would activate the focused command with its bindings.
    pub activation: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    /// Moving up from the top row may return to a preceding search field.
    Focus {
        index: usize,
        try_field: bool,
    },
    OpenSubmenu,
    CloseSubmenu {
        escape: bool,
    },
    AwaitText,
}

pub(super) fn menu(state: MenuState, input: KeyInput<'_>) -> Option<MenuAction> {
    if input.ctrl || input.alt || input.meta || state.index >= state.count {
        return None;
    }
    let index = state.index;
    let last = state.count - 1;
    let columns = state.columns.unwrap_or(1).clamp(1, state.count);
    let horizontal = matches!(input.key, "ArrowLeft" | "ArrowRight");
    let backward = (input.key == "ArrowLeft") != state.rtl;
    let target = match input.key {
        "Home" => Some(0),
        "End" => Some(last),
        "ArrowUp" => Some(index.checked_sub(columns).unwrap_or(last)),
        "ArrowDown" if state.columns.is_some() => Some(index.saturating_add(columns).min(last)),
        "ArrowDown" => Some((index + 1) % state.count),
        _ if horizontal && state.columns.is_some() && !state.has_submenu => Some(if backward {
            index.saturating_sub(1)
        } else {
            (index + 1).min(last)
        }),
        _ => None,
    };
    if let Some(index) = target {
        return Some(MenuAction::Focus {
            index,
            try_field: input.key == "ArrowUp" && state.index < columns,
        });
    }
    if state.has_submenu && (state.activation || (horizontal && !backward)) {
        return Some(MenuAction::OpenSubmenu);
    }
    if input.key == "Escape" || (horizontal && backward) {
        return Some(MenuAction::CloseSubmenu {
            escape: input.key == "Escape",
        });
    }
    let mut chars = input.key.chars();
    (!state.activation && chars.next().is_some_and(|c| !c.is_control()) && chars.next().is_none())
        .then_some(MenuAction::AwaitText)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ElementBehaviorAction, ElementBehaviorState, dispatch_element_key};
    use ElementKind::{
        Button, Checkbox, CommandButton, CommandItem, IconButton, LinkButton, ListItem, Menu,
        MenuItem, Option as SelectOption, PreferenceRow, Radio, Shape, Slider, Switch, Tab,
        ToggleButton,
    };
    use mesh_core_elements::ElementKind;

    fn control(kind: ElementKind, phase: KeyPhase, key: &str, rtl: bool) -> Option<ControlAction> {
        let state = ControlState {
            phase,
            button_keys: &["f1".into(), "Space".into()],
            toggle_keys: &["F2".into()],
            rtl,
        };
        match dispatch_element_key(
            kind,
            ElementBehaviorState::Control(state),
            KeyInput::new(key),
        ) {
            Some(ElementBehaviorAction::Control(action)) => Some(action),
            None => None,
            _ => panic!("unexpected action for {kind:?}"),
        }
    }

    #[test]
    fn buttons_act_on_press_or_a_standalone_release_but_never_twice() {
        for kind in [
            Button,
            IconButton,
            ToggleButton,
            CommandButton,
            LinkButton,
            Shape,
        ] {
            for input in ["F1", "Space", " "] {
                for phase in [KeyPhase::Press, KeyPhase::Release] {
                    assert_eq!(
                        control(kind, phase, input, false),
                        Some(ControlAction::ActivateButton)
                    );
                }
                assert_eq!(
                    control(kind, KeyPhase::ReleaseAfterActivation, input, false),
                    Some(ControlAction::ConsumeRelease)
                );
            }
            assert_eq!(control(kind, KeyPhase::Press, "Enter", false), None);
            assert_eq!(control(kind, KeyPhase::Release, "F2", false), None);
        }
    }

    #[test]
    fn choices_and_command_rows_use_the_toggle_binding_on_release() {
        for kind in [
            Switch,
            Checkbox,
            Radio,
            SelectOption,
            Tab,
            ListItem,
            MenuItem,
            CommandItem,
            PreferenceRow,
        ] {
            let expected = match kind {
                Switch | Checkbox | Radio | SelectOption => ControlAction::ActivateChoice,
                _ => ControlAction::ActivateItem,
            };
            assert_eq!(control(kind, KeyPhase::Press, "F2", false), None);
            assert_eq!(control(kind, KeyPhase::Release, "F1", false), None);
            assert_eq!(
                control(kind, KeyPhase::Release, "f2", false),
                Some(expected)
            );
        }
        for kind in [SelectOption, MenuItem, CommandItem, PreferenceRow] {
            assert_eq!(
                control(kind, KeyPhase::Press, "ArrowUp", false),
                Some(ControlAction::FocusSibling(RovingStep::Previous))
            );
            assert_eq!(
                control(kind, KeyPhase::Press, "ArrowDown", false),
                Some(ControlAction::FocusSibling(RovingStep::Next))
            );
        }
        assert_eq!(control(Slider, KeyPhase::Press, "F1", false), None);
    }

    #[test]
    fn tabs_wrap_and_only_reverse_horizontal_arrows_in_rtl() {
        for (key, ltr_index, rtl_index) in [
            ("Home", 0, 0),
            ("End", 2, 2),
            ("ArrowLeft", 2, 1),
            ("ArrowRight", 1, 2),
            ("ArrowUp", 2, 2),
            ("ArrowDown", 1, 1),
        ] {
            for (rtl, expected) in [(false, ltr_index), (true, rtl_index)] {
                let Some(ControlAction::SelectTab(step)) = control(Tab, KeyPhase::Press, key, rtl)
                else {
                    panic!("no tab action for {key}");
                };
                assert_eq!(step.wrapped_index(0, 3), Some(expected));
                assert_eq!(step.wrapped_index(0, 0), None);
                assert_eq!(step.wrapped_index(3, 3), None);
                assert_eq!(control(Tab, KeyPhase::Release, key, rtl), None);
            }
        }
    }

    const ROWS: MenuState = MenuState {
        index: 0,
        count: 5,
        columns: None,
        rtl: false,
        has_submenu: false,
        activation: false,
    };

    fn navigate(state: MenuState, key: &str) -> Option<MenuAction> {
        match dispatch_element_key(Menu, ElementBehaviorState::Menu(state), KeyInput::new(key)) {
            Some(ElementBehaviorAction::Menu(action)) => Some(action),
            None => None,
            _ => panic!("unexpected menu action"),
        }
    }

    #[test]
    fn menus_wrap_or_step_by_layout_columns_and_offer_the_preceding_search_field() {
        let focus = |index, try_field| Some(MenuAction::Focus { index, try_field });
        assert_eq!(navigate(ROWS, "ArrowUp"), focus(4, true));
        assert_eq!(
            navigate(MenuState { index: 4, ..ROWS }, "ArrowDown"),
            focus(0, false)
        );
        let grid = MenuState {
            index: 2,
            columns: Some(3),
            ..ROWS
        };
        assert_eq!(navigate(grid, "ArrowUp"), focus(4, true));
        assert_eq!(navigate(grid, "ArrowDown"), focus(4, false));
        assert_eq!(
            navigate(MenuState { index: 4, ..grid }, "ArrowUp"),
            focus(1, false)
        );
        assert_eq!(navigate(grid, "ArrowLeft"), focus(1, false));
        assert_eq!(
            navigate(MenuState { rtl: true, ..grid }, "ArrowLeft"),
            focus(3, false)
        );
        assert_eq!(navigate(grid, "Home"), focus(0, false));
        assert_eq!(navigate(grid, "End"), focus(4, false));
        assert_eq!(navigate(MenuState { count: 0, ..ROWS }, "Home"), None);
        assert_eq!(navigate(MenuState { index: 5, ..ROWS }, "End"), None);
    }

    #[test]
    fn submenus_respect_direction_and_remapped_activation_before_typeahead() {
        let nested = MenuState {
            has_submenu: true,
            rtl: true,
            ..ROWS
        };
        assert_eq!(navigate(nested, "ArrowLeft"), Some(MenuAction::OpenSubmenu));
        assert_eq!(
            navigate(nested, "ArrowRight"),
            Some(MenuAction::CloseSubmenu { escape: false })
        );
        assert_eq!(
            navigate(nested, "Escape"),
            Some(MenuAction::CloseSubmenu { escape: true })
        );
        assert_eq!(navigate(nested, "Enter"), None);
        assert_eq!(navigate(nested, "é"), Some(MenuAction::AwaitText));
        assert_eq!(
            navigate(
                MenuState {
                    activation: true,
                    ..nested
                },
                "x"
            ),
            Some(MenuAction::OpenSubmenu)
        );
        assert_eq!(
            navigate(
                MenuState {
                    activation: true,
                    ..ROWS
                },
                "x"
            ),
            None
        );
        assert_eq!(menu(ROWS, KeyInput::new("a").with_ctrl()), None);
    }
}

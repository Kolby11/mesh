use mesh_core_frontend_shell_adapter::KeyModifiers;
use mesh_core_presentation::KeyMods;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Modifier {
    Control,
    Shift,
    Alt,
}

impl Modifier {
    fn for_key(key: &str) -> Option<Self> {
        match key {
            "Control_L" | "Control_R" | "LeftCtrl" | "RightCtrl" | "Ctrl" => Some(Self::Control),
            "Shift_L" | "Shift_R" | "LeftShift" | "RightShift" | "Shift" => Some(Self::Shift),
            "Alt_L" | "Alt_R" | "LeftAlt" | "RightAlt" | "Alt" => Some(Self::Alt),
            _ => None,
        }
    }

    fn alone(self, mods: &KeyMods) -> bool {
        match self {
            Self::Control => !mods.shift && !mods.alt,
            Self::Shift => !mods.ctrl && !mods.alt,
            Self::Alt => !mods.ctrl && !mods.shift,
        }
    }
}

/// One-shot shortcut modifiers. The press and release of a physical chord
/// must never arm the next key. Only an uninterrupted tap can do that.
#[derive(Default)]
pub(in crate::shell) struct StickyKeys {
    owner: Option<String>,
    tapping: Option<Modifier>,
    latched: KeyModifiers,
    active: Option<(String, KeyModifiers)>,
}

impl StickyKeys {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    fn check_owner(&mut self, surface: &str) {
        if self.owner.as_deref().is_some_and(|id| id != surface) {
            self.clear();
        }
    }

    /// Merge latched modifiers into a press, returning only the synthetic bits.
    pub(super) fn pressed(
        &mut self,
        surface: &str,
        key: &str,
        mods: &mut KeyMods,
        repeat: bool,
    ) -> KeyModifiers {
        self.check_owner(surface);
        if key == "Escape" {
            self.clear();
            return KeyModifiers::default();
        }
        if !repeat {
            let previous = self.tapping.take();
            if let Some(modifier) = Modifier::for_key(key) {
                if previous.is_none() && modifier.alone(mods) {
                    self.owner.get_or_insert_with(|| surface.to_owned());
                    self.tapping = Some(modifier);
                }
                return KeyModifiers::default();
            }
            let latched = std::mem::take(&mut self.latched);
            self.active = (latched != KeyModifiers::default()).then(|| (key.to_owned(), latched));
        }
        let Some((_, latched)) = self.active.as_ref().filter(|(active, _)| active == key) else {
            return KeyModifiers::default();
        };
        let synthetic = KeyModifiers {
            ctrl: latched.ctrl && !mods.ctrl,
            shift: latched.shift && !mods.shift,
            alt: latched.alt && !mods.alt,
        };
        mods.ctrl |= latched.ctrl;
        mods.shift |= latched.shift;
        mods.alt |= latched.alt;
        synthetic
    }

    pub(super) fn released(&mut self, surface: &str, key: &str) -> KeyModifiers {
        self.check_owner(surface);
        if let Some(modifier) = Modifier::for_key(key)
            && self.tapping.take() == Some(modifier)
        {
            match modifier {
                Modifier::Control => self.latched.ctrl ^= true,
                Modifier::Shift => self.latched.shift ^= true,
                Modifier::Alt => self.latched.alt ^= true,
            }
        }
        self.active
            .take_if(|(active, _)| active == key)
            .map(|(_, latched)| latched)
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap(state: &mut StickyKeys, key: &str) {
        state.pressed("launcher", key, &mut KeyMods::default(), false);
        state.released("launcher", key);
    }

    #[test]
    fn sticky_keys_stack_cancel_and_stay_on_their_surface() {
        let mut state = StickyKeys::default();
        tap(&mut state, "Alt_L");
        tap(&mut state, "Control_R");
        tap(&mut state, "Shift_L");
        tap(&mut state, "Alt_L");
        let mut mods = KeyMods::default();
        let synthetic = state.pressed("launcher", "Tab", &mut mods, false);
        assert!(mods.ctrl && mods.shift && !mods.alt);
        assert_eq!(state.released("launcher", "Tab"), synthetic);
        tap(&mut state, "Shift_R");
        tap(&mut state, "Escape");
        assert_eq!(state.latched, KeyModifiers::default());
        tap(&mut state, "Control_L");
        assert!(state.latched.ctrl);
        let mut mods = KeyMods::default();
        state.pressed("settings", "x", &mut mods, false);
        assert!(!mods.ctrl);
    }

    #[test]
    fn sticky_keys_never_rearm_after_a_physical_chord() {
        let mut state = StickyKeys::default();
        let mut mods = KeyMods::default();
        state.pressed("launcher", "Control_L", &mut mods, false);
        mods.ctrl = true;
        state.pressed("launcher", "x", &mut mods, false);
        state.released("launcher", "x");
        state.released("launcher", "Control_L");
        assert_eq!(state.latched, KeyModifiers::default());
    }
}

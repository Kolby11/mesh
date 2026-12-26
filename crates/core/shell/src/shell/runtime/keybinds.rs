use super::super::*;
use mesh_core_config::{
    SHELL_NAMESPACE,
    keybinds::{KeyChord, normalize_key},
};
use mesh_core_debug::DebugKeybindEntry;
use serde_json::{Value, json};

/// One keyboard mutation changes one leaf. Automatic assignments replace the
/// whole surface map so keys for removed (or now pinned) actions go away.
fn keyboard_patch<'a>(field: &'a str, mut value: &'a Value) -> Option<(Vec<&'a str>, &'a Value)> {
    let levels = match field {
        "assigned" if !value.is_null() => 1,
        "shell_shortcuts" => 1,
        "surface_shortcuts" => 2,
        _ => 0,
    };
    let mut path = vec!["keyboard", field];
    for _ in 0..levels {
        let map = value.as_object()?;
        if map.len() != 1 {
            return None;
        }
        let (key, child) = map.iter().next()?;
        path.push(key);
        value = child;
    }
    Some((path, value))
}

pub(super) fn keyboard_write_key(field: &str, value: &Value) -> String {
    let Some((path, _)) = keyboard_patch(field, value) else {
        return format!("keyboard:{field}");
    };
    format!("keyboard:{}", json!(path))
}

fn sparse_write(target: &mut Value, path: &[&str], value: &Value) {
    let Some((key, rest)) = path.split_first() else {
        *target = value.clone();
        return;
    };
    if !target.is_object() {
        if value.is_null() {
            return;
        }
        *target = json!({});
    }
    let map = target.as_object_mut().expect("object above");
    let child = map.entry(*key).or_insert(Value::Null);
    sparse_write(child, rest, value);
    if child.is_null() || child.as_object().is_some_and(|object| object.is_empty()) {
        map.remove(*key);
    }
}

fn override_error(
    entries: &[DebugKeybindEntry],
    keyboard: &mesh_core_config::KeyboardSettings,
    surface: &str,
    action: &str,
    value: &Value,
) -> Option<&'static str> {
    let Some(target) = entries
        .iter()
        .find(|entry| entry.surface_id == surface && entry.action_id == action)
    else {
        return Some("shortcut_unknown_action");
    };
    if value.is_null() {
        return None;
    }
    let Some(chord) = value
        .get("key")
        .and_then(Value::as_str)
        .and_then(KeyChord::parse)
    else {
        return Some("shortcut_invalid");
    };
    if chord.override_error(keyboard).is_some() {
        return Some("shortcut_reserved");
    }
    if target.trigger_kind == "ordinal" && !matches!(chord.key.as_bytes(), [b'1'..=b'9']) {
        return Some("shortcut_ordinal");
    }
    for entry in entries {
        if entry.key.is_empty()
            || entry.source == "auto"
            || (entry.surface_id == surface && entry.action_id == action)
            || (surface != "shell"
                && entry.surface_id != "shell"
                && (entry.surface_id != surface || entry.scope != target.scope))
        {
            continue;
        }
        let same_key = if entry.trigger_kind == "ordinal" {
            chord.key.len() == 1 && entry.key.contains(&chord.key)
        } else {
            normalize_key(&entry.key) == chord.key
        };
        let has = |names: &[&str]| {
            entry
                .modifiers
                .iter()
                .any(|modifier| names.iter().any(|name| modifier.eq_ignore_ascii_case(name)))
        };
        if same_key
            && chord.ctrl == has(&["ctrl", "control"])
            && chord.alt == has(&["alt", "option"])
            && chord.shift == has(&["shift"])
        {
            return Some("shortcut_conflict");
        }
    }
    None
}

impl Shell {
    pub(in crate::shell) fn apply_set_keyboard_setting(
        &mut self,
        field: &str,
        patch: Value,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let Some((path, value)) = keyboard_patch(field, &patch) else {
            return Err(ShellRunError::Package("shortcut_invalid".into()));
        };
        if matches!(field, "shell_shortcuts" | "surface_shortcuts") {
            let (surface, action) = if field == "shell_shortcuts" {
                ("shell", path[2])
            } else {
                (path[2], path[3])
            };
            // Check the effective shortcuts just before applying this write:
            // a previously queued edit can have changed them in the meantime.
            if let Some(reason) = override_error(
                &self.collect_keybind_entries(),
                &self.settings.keyboard,
                surface,
                action,
                value,
            ) {
                return Err(ShellRunError::Package(reason.into()));
            }
        }
        let per_user = matches!(
            field,
            "assigned" | "key_priority" | "hint_mode" | "hint_corner"
        );
        let candidate = self.prepare_control_plane_settings(|shared, profile| {
            if let Some(profile) = profile {
                let mut target = profile
                    .settings
                    .get(SHELL_NAMESPACE)
                    .cloned()
                    .unwrap_or(json!({}));
                let inherited = value.is_null()
                    && path
                        .iter()
                        .try_fold(&target, |v, key| v.get(*key))
                        .is_none();
                if per_user {
                    // Older versions wrote these preferences to the profile.
                    // Release only the edited key so it follows its shared value.
                    sparse_write(&mut target, &path, &Value::Null);
                } else if !inherited {
                    sparse_write(&mut target, &path, value);
                }
                if target.as_object().is_some_and(|object| object.is_empty()) {
                    profile.settings.remove(SHELL_NAMESPACE);
                } else {
                    profile.settings.insert(SHELL_NAMESPACE.into(), target);
                }
                if !per_user && !inherited {
                    return Ok(());
                }
            }
            let mut target = shared
                .to_value()
                .get(SHELL_NAMESPACE)
                .cloned()
                .unwrap_or(json!({}));
            sparse_write(&mut target, &path, value);
            shared.set_namespace(SHELL_NAMESPACE, target);
            Ok(())
        });
        let result = candidate.and_then(|candidate| {
            self.commit_control_plane_settings(candidate, None, None, false, false)
        });
        match result {
            Err(error) if field == "assigned" && !patch.is_null() => {
                // Allocation is deterministic and remains usable without a
                // cache in a read-only session or a composition preview.
                tracing::warn!("keyboard assignment cache not saved: {error}");
                Ok(VecDeque::new())
            }
            result => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keybind_writes_coalesce_only_for_the_same_surface_and_action() {
        let key = |surface: &str, action: &str, key: &str| {
            keyboard_write_key(
                "surface_shortcuts",
                &json!({surface: {action: {"key":key}}}),
            )
        };
        assert_eq!(key("a", "b", "q"), key("a", "b", "s"));
        assert_ne!(key("a", "b", "q"), key("b", "b", "q"));
        assert_ne!(key("a", "b", "q"), key("a", "c", "q"));
        assert_ne!(key("a:b", "c", "q"), key("a", "b:c", "q"));
        let assigned = |surface: &str| keyboard_write_key("assigned", &json!({surface:{"a":"z"}}));
        assert_ne!(assigned("a"), assigned("b"));
        assert_ne!(assigned("a"), keyboard_write_key("assigned", &Value::Null));
    }
}

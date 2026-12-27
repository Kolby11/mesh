use super::types::CoreRequest;
use mesh_core_debug::{DEBUG_INTERFACE, DEBUG_SOURCE_MODULE_ID};
use mesh_core_service::InterfaceProvider;
use serde_json::Value;

/// A command implemented by a core-owned provider.
///
/// Core-owned providers still use the same interface and provider identity as
/// module-backed services. Only the final host action is kept in Rust; the
/// routing, capability, contract, and state paths remain generic.
#[derive(Debug, Clone, Copy)]
pub(super) struct CoreServiceCommand {
    pub(super) name: &'static str,
    translate: fn(&Value) -> Option<CoreRequest>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct CoreServiceProvider {
    pub(super) interface: &'static str,
    /// Must equal the built-in contract's version, or no consumer binds.
    version: &'static str,
    pub(super) base_module: &'static str,
    pub(super) provider_module: &'static str,
    pub(super) backend_name: &'static str,
    pub(super) priority: u32,
    commands: &'static [CoreServiceCommand],
}

impl CoreServiceProvider {
    pub(super) fn interface_provider(self) -> InterfaceProvider {
        InterfaceProvider {
            interface: self.interface.to_string(),
            version: Some(self.version.to_string()),
            base_module: Some(self.base_module.to_string()),
            provider_module: self.provider_module.to_string(),
            backend_name: self.backend_name.to_string(),
            priority: self.priority,
        }
    }

    fn command(self, name: &str) -> Option<CoreServiceCommand> {
        self.commands
            .iter()
            .find(|command| command.name == name)
            .copied()
    }
}

/// Registry for host-backed providers that have no separate process. Keeping
/// their identities and command adapters in one registry prevents service
/// names from leaking into the generic dispatch path.
#[derive(Debug, Clone)]
pub(super) struct CoreServiceRegistry {
    providers: Vec<CoreServiceProvider>,
}

impl CoreServiceRegistry {
    pub(super) fn builtin() -> Self {
        Self {
            providers: vec![
                CoreServiceProvider {
                    interface: DEBUG_INTERFACE,
                    version: "1.0",
                    base_module: "@mesh/debug",
                    provider_module: DEBUG_SOURCE_MODULE_ID,
                    backend_name: "Shell",
                    priority: 100,
                    commands: &DEBUG_COMMANDS,
                },
                CoreServiceProvider {
                    interface: "mesh.theme",
                    version: "1.1",
                    base_module: "@mesh/theme-interface",
                    provider_module: "@mesh/shell",
                    backend_name: "Shell Theme",
                    priority: 200,
                    commands: &THEME_COMMANDS,
                },
                CoreServiceProvider {
                    interface: "mesh.keybinds",
                    version: "1.1",
                    base_module: "@mesh/keybinds-interface",
                    provider_module: "@mesh/shell",
                    backend_name: "Shell Keybinds",
                    priority: 200,
                    commands: &KEYBIND_COMMANDS,
                },
                CoreServiceProvider {
                    interface: "mesh.locale",
                    version: "1.0",
                    base_module: "@mesh/locale-interface",
                    provider_module: "@mesh/shell",
                    backend_name: "Shell Locale",
                    priority: 200,
                    commands: &[],
                },
                CoreServiceProvider {
                    interface: "mesh.settings",
                    version: "1.0",
                    base_module: "@mesh/settings-interface",
                    provider_module: "@mesh/shell",
                    backend_name: "Shell Settings Store",
                    priority: 200,
                    commands: &[],
                },
                CoreServiceProvider {
                    interface: mesh_core_frontend_shell_adapter::PACKAGES_INTERFACE,
                    version: mesh_core_frontend_shell_adapter::PACKAGES_INTERFACE_VERSION,
                    base_module: "@mesh/packages-interface",
                    provider_module: "@mesh/shell",
                    backend_name: "Shell Package Graph",
                    priority: 200,
                    commands: &[],
                },
                CoreServiceProvider {
                    interface: mesh_core_frontend_shell_adapter::SESSION_LOCK_INTERFACE,
                    version: "1.0",
                    base_module: "@mesh/session-lock-interface",
                    provider_module: "@mesh/shell",
                    backend_name: "Shell Session Lock",
                    priority: 200,
                    commands: &SESSION_LOCK_COMMANDS,
                },
                CoreServiceProvider {
                    interface: "mesh.capture",
                    version: "1.0",
                    base_module: "@mesh/capture-interface",
                    provider_module: "@mesh/shell",
                    backend_name: "Shell Window Capture",
                    priority: 200,
                    commands: &[],
                },
                CoreServiceProvider {
                    interface: mesh_core_frontend_shell_adapter::AUTH_AGENT_INTERFACE,
                    version: "1.0",
                    base_module: "@mesh/auth-agent-interface",
                    provider_module: "@mesh/shell",
                    backend_name: "Shell Authentication Agent",
                    priority: 200,
                    commands: &[],
                },
                CoreServiceProvider {
                    interface: mesh_core_diagnostics::DIAGNOSTICS_INTERFACE,
                    version: "1.1",
                    base_module: "@mesh/diagnostics-interface",
                    provider_module: "@mesh/shell",
                    backend_name: "Shell Diagnostics",
                    priority: 200,
                    commands: &[],
                },
                CoreServiceProvider {
                    interface: mesh_core_frontend_shell_adapter::AUTOMATION_INTERFACE,
                    version: "1.0",
                    base_module: "@mesh/automation-interface",
                    provider_module: "@mesh/shell",
                    backend_name: "Shell Automation",
                    priority: 200,
                    commands: &[],
                },
                CoreServiceProvider {
                    interface: "mesh.composition",
                    version: "1.0",
                    base_module: "@mesh/composition-interface",
                    provider_module: "@mesh/shell",
                    backend_name: "Shell Composition",
                    priority: 200,
                    commands: &[],
                },
            ],
        }
    }

    pub(super) fn providers(&self) -> impl Iterator<Item = &CoreServiceProvider> {
        self.providers.iter()
    }

    pub(super) fn provider_for(&self, interface: &str) -> Option<CoreServiceProvider> {
        self.providers
            .iter()
            .find(|provider| provider.interface == interface)
            .copied()
    }

    pub(super) fn provider_id(&self, interface: &str) -> Option<&'static str> {
        self.provider_for(interface)
            .map(|provider| provider.provider_module)
    }

    pub(super) fn is_provider(&self, interface: &str, provider_module: &str) -> bool {
        self.provider_for(interface)
            .is_some_and(|provider| provider.provider_module == provider_module)
    }

    pub(super) fn request(
        &self,
        interface: &str,
        command: &str,
        payload: &Value,
    ) -> Option<CoreRequest> {
        let provider = self.provider_for(interface)?;
        let command = provider.command(command)?;
        (command.translate)(payload)
    }
}

const DEBUG_COMMANDS: [CoreServiceCommand; 6] = [
    CoreServiceCommand {
        name: "toggle_overlay",
        translate: |_| Some(CoreRequest::ToggleDebugOverlay),
    },
    CoreServiceCommand {
        name: "toggle_layout_bounds",
        translate: |_| Some(CoreRequest::ToggleDebugLayoutBounds),
    },
    CoreServiceCommand {
        name: "toggle_element_picker",
        translate: |_| Some(CoreRequest::ToggleDebugElementPicker),
    },
    CoreServiceCommand {
        name: "open_source",
        translate: translate_open_debug_source,
    },
    CoreServiceCommand {
        name: "toggle_profiling",
        translate: |_| Some(CoreRequest::ToggleDebugProfiling),
    },
    CoreServiceCommand {
        name: "run_benchmark",
        translate: translate_run_debug_benchmark,
    },
];

fn shortcut_override(payload: &Value, value: Value) -> Option<CoreRequest> {
    let surface = required_text(payload, "surface")?;
    let action = required_text(payload, "action")?;
    Some(if surface == "shell" {
        CoreRequest::SetKeyboardSetting {
            field: "shell_shortcuts".into(),
            value: serde_json::json!({ action: value }),
        }
    } else {
        CoreRequest::SetKeyboardSetting {
            field: "surface_shortcuts".into(),
            value: serde_json::json!({ surface: { action: value } }),
        }
    })
}

const KEYBIND_COMMANDS: [CoreServiceCommand; 4] = [
    CoreServiceCommand {
        name: "set_option",
        translate: |payload| {
            let name = required_text(payload, "name")?;
            let value = required_text(payload, "value")?;
            if name == "sticky_keys" {
                return Some(CoreRequest::SetKeyboardSetting {
                    field: name,
                    value: serde_json::Value::Bool(value.parse().ok()?),
                });
            }
            let allowed = match name.as_str() {
                "key_priority" => {
                    value.len() <= 1024
                        && !value.chars().any(char::is_control)
                        && !mesh_core_config::keybinds::parse_key_priority(&value).is_empty()
                }
                "hint_mode" => matches!(value.as_str(), "hold" | "toggle" | "both"),
                "hint_corner" => matches!(
                    value.as_str(),
                    "top-left" | "top-right" | "bottom-left" | "bottom-right"
                ),
                _ => false,
            };
            allowed.then(|| CoreRequest::SetKeyboardSetting {
                field: name,
                value: serde_json::Value::String(value),
            })
        },
    },
    CoreServiceCommand {
        name: "reassign",
        // A null patch removes the saved assignments, so every auto action
        // takes its key from the priority list again.
        translate: |_| {
            Some(CoreRequest::SetKeyboardSetting {
                field: "assigned".into(),
                value: serde_json::Value::Null,
            })
        },
    },
    CoreServiceCommand {
        name: "remap",
        translate: |payload| {
            let key = required_text(payload, "key")?;
            shortcut_override(payload, serde_json::json!({ "key": key.trim() }))
        },
    },
    CoreServiceCommand {
        name: "clear",
        translate: |payload| shortcut_override(payload, Value::Null),
    },
];

const THEME_COMMANDS: [CoreServiceCommand; 9] = [
    CoreServiceCommand {
        name: "set_theme",
        translate: |payload| {
            let scope = match payload.get("scope") {
                None | Some(serde_json::Value::Null) => None,
                Some(scope) => Some(mesh_core_frontend_shell_adapter::ThemeScope::parse(
                    scope.as_str()?,
                )?),
            };
            Some(CoreRequest::SetTheme {
                theme_id: required_text(payload, "theme_id")?,
                scope,
            })
        },
    },
    CoreServiceCommand {
        name: "set_icon_theme",
        translate: |payload| {
            Some(CoreRequest::SetIconTheme {
                theme_id: required_text(payload, "theme_id")?,
            })
        },
    },
    CoreServiceCommand {
        name: "set_sound_theme",
        translate: |payload| {
            Some(CoreRequest::SetSoundTheme {
                theme_id: payload.get("theme_id")?.as_str()?.to_owned(),
            })
        },
    },
    CoreServiceCommand {
        name: "set_mode",
        translate: |payload| {
            Some(CoreRequest::SetThemeMode {
                mode: required_text(payload, "mode")?,
            })
        },
    },
    CoreServiceCommand {
        name: "set_font_size",
        translate: |payload| {
            Some(CoreRequest::SetFontSize {
                size: u32::try_from(payload.get("size")?.as_u64()?).ok()?,
            })
        },
    },
    CoreServiceCommand {
        name: "set_shell_scale",
        translate: |payload| {
            Some(CoreRequest::SetShellScale {
                scale: u32::try_from(payload.get("scale")?.as_u64()?).ok()?,
            })
        },
    },
    CoreServiceCommand {
        name: "set_font_family",
        translate: |payload| {
            Some(CoreRequest::SetFontFamily {
                family: required_text(payload, "family")?,
            })
        },
    },
    CoreServiceCommand {
        name: "set_tokens",
        translate: |payload| {
            let accessibility = match payload.get("layer") {
                None | Some(Value::Null) => false,
                Some(Value::String(layer)) if layer == "user" => false,
                Some(Value::String(layer)) if layer == "accessibility" => true,
                Some(_) => return None,
            };
            Some(CoreRequest::SetThemeTokens {
                tokens: payload.get("tokens")?.as_object()?.clone(),
                accessibility,
            })
        },
    },
    CoreServiceCommand {
        name: "set_backdrop_image",
        translate: |payload| {
            Some(CoreRequest::SetBackdropImage {
                path: required_text(payload, "path")?,
            })
        },
    },
];

const SESSION_LOCK_COMMANDS: [CoreServiceCommand; 2] = [
    CoreServiceCommand {
        name: "lock",
        translate: |_| Some(CoreRequest::LockSession),
    },
    CoreServiceCommand {
        name: "authenticate",
        translate: |_| Some(CoreRequest::AuthenticateSession),
    },
];

fn required_text(payload: &Value, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
}

fn translate_open_debug_source(payload: &Value) -> Option<CoreRequest> {
    let path = required_text(payload, "path")?;
    let line = payload
        .get("line")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, u64::from(u32::MAX)) as u32;
    Some(CoreRequest::OpenDebugSource { path, line })
}

fn translate_run_debug_benchmark(payload: &Value) -> Option<CoreRequest> {
    Some(CoreRequest::RunDebugBenchmark {
        scenario_id: required_text(payload, "scenario_id")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_registry_exposes_core_provider_metadata() {
        let registry = CoreServiceRegistry::builtin();

        assert!(registry.is_provider(DEBUG_INTERFACE, DEBUG_SOURCE_MODULE_ID));
        assert_eq!(registry.provider_id("mesh.theme"), Some("@mesh/shell"));
        assert_eq!(registry.provider_id("mesh.locale"), Some("@mesh/shell"));
        assert!(registry.is_provider("mesh.settings", "@mesh/shell"));
        assert!(registry.is_provider("mesh.diagnostics", "@mesh/shell"));
        assert!(registry.is_provider("mesh.capture", "@mesh/shell"));
        assert_eq!(registry.providers().count(), 12);
    }

    #[test]
    fn keybind_commands_translate_to_keyboard_setting_writes() {
        let registry = CoreServiceRegistry::builtin();
        let request = |command: &str, payload: serde_json::Value| {
            registry.request("mesh.keybinds", command, &payload)
        };

        assert!(matches!(
            request("remap", serde_json::json!({ "surface": "shell", "action": "help", "key": "ctrl+/" })),
            Some(CoreRequest::SetKeyboardSetting { field, value })
                if field == "shell_shortcuts" && value["help"]["key"] == "ctrl+/"
        ));
        assert!(matches!(
            request("remap", serde_json::json!({ "surface": "@mesh/dock", "action": "radial", "key": "r" })),
            Some(CoreRequest::SetKeyboardSetting { field, value })
                if field == "surface_shortcuts" && value["@mesh/dock"]["radial"]["key"] == "r"
        ));
        assert!(matches!(
            request("set_option", serde_json::json!({ "name": "hint_mode", "value": "hold" })),
            Some(CoreRequest::SetKeyboardSetting { field, .. }) if field == "hint_mode"
        ));
        for enabled in [true, false] {
            assert!(matches!(
                request("set_option", serde_json::json!({ "name": "sticky_keys", "value": enabled.to_string() })),
                Some(CoreRequest::SetKeyboardSetting { field, value })
                    if field == "sticky_keys" && value.as_bool() == Some(enabled)
            ));
        }
        assert!(
            request(
                "set_option",
                serde_json::json!({ "name": "sticky_keys", "value": "sometimes" })
            )
            .is_none()
        );
        assert!(
            request(
                "set_option",
                serde_json::json!({ "name": "hint_mode", "value": "sometimes" })
            )
            .is_none()
        );
        assert!(
            request(
                "set_option",
                serde_json::json!({ "name": "shell_shortcuts", "value": "x" })
            )
            .is_none()
        );
        assert!(matches!(
            request("clear", serde_json::json!({"surface":"shell", "action":"help"})),
            Some(CoreRequest::SetKeyboardSetting { field, value })
                if field == "shell_shortcuts" && value == serde_json::json!({"help":null})
        ));
        assert!(matches!(
            request("clear", serde_json::json!({"surface":"@mesh/dock", "action":"radial"})),
            Some(CoreRequest::SetKeyboardSetting { field, value })
                if field == "surface_shortcuts" && value == serde_json::json!({"@mesh/dock":{"radial":null}})
        ));
        assert!(
            request("set_option", serde_json::json!({"name":"key_priority", "value":" , ,"})).is_none()
        );
        assert!(matches!(
            request("reassign", serde_json::json!({})),
            Some(CoreRequest::SetKeyboardSetting { field, value }) if field == "assigned" && value.is_null()
        ));
    }

    #[test]
    fn builtin_registry_translates_debug_and_theme_commands() {
        let registry = CoreServiceRegistry::builtin();

        assert!(matches!(
            registry.request(DEBUG_INTERFACE, "toggle_profiling", &serde_json::json!({})),
            Some(CoreRequest::ToggleDebugProfiling)
        ));
        assert!(matches!(
            registry.request(
                DEBUG_INTERFACE,
                "open_source",
                &serde_json::json!({ "path": "/tmp/main.mesh", "line": 42 })
            ),
            Some(CoreRequest::OpenDebugSource { path, line })
                if path == "/tmp/main.mesh" && line == 42
        ));
        assert!(matches!(
            registry.request(
                "mesh.theme",
                "set_theme",
                &serde_json::json!({ "theme_id": "nord" })
            ),
            Some(CoreRequest::SetTheme { theme_id, scope: None }) if theme_id == "nord"
        ));
        assert!(matches!(
            registry.request(
                "mesh.theme",
                "set_mode",
                &serde_json::json!({ "mode": "light" })
            ),
            Some(CoreRequest::SetThemeMode { mode }) if mode == "light"
        ));
        assert!(
            registry
                .request("mesh.locale", "set_locale", &serde_json::json!({}))
                .is_none()
        );
    }

    #[test]
    fn session_lock_commands_name_no_password() {
        let registry = CoreServiceRegistry::builtin();
        let interface = mesh_core_frontend_shell_adapter::SESSION_LOCK_INTERFACE;
        assert!(matches!(
            registry.request(interface, "lock", &serde_json::json!({})),
            Some(CoreRequest::LockSession)
        ));
        assert!(matches!(
            registry.request(interface, "authenticate", &serde_json::json!({})),
            Some(CoreRequest::AuthenticateSession)
        ));
        assert!(
            registry
                .request(interface, "unlock", &serde_json::json!({}))
                .is_none()
        );
    }

    #[test]
    fn theme_token_command_accepts_only_known_override_layers() {
        let registry = CoreServiceRegistry::builtin();
        let request = |payload| registry.request("mesh.theme", "set_tokens", &payload);
        assert!(matches!(
            request(serde_json::json!({"tokens": {"glass.example": null}})),
            Some(CoreRequest::SetThemeTokens {
                accessibility: false,
                ..
            })
        ));
        assert!(matches!(
            request(serde_json::json!({
                "tokens": {"glass.example": "none"},
                "layer": "accessibility",
            })),
            Some(CoreRequest::SetThemeTokens {
                accessibility: true,
                ..
            })
        ));
        for invalid in [serde_json::json!("unknown"), serde_json::json!(true)] {
            assert!(request(serde_json::json!({"tokens": {}, "layer": invalid})).is_none());
        }
    }
}

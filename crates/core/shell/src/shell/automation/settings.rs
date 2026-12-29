//! Reading and writing settings for automation clients
//! (docs/spec/11-automation-ipc.md §3.2 and §4.3). Writes go through the same
//! typed requests as every other writer.

use super::act::automation_source;
use super::protocol::{self, RpcError};
use super::{Reply, Respond, SETTINGS_SECTION};
use crate::shell::Shell;
use crate::shell::types::{CoreRequest, EffectOrigin};
use mesh_core_config::settings::redacted_secret;
use mesh_core_config::{SHELL_NAMESPACE, SettingsStore};
use mesh_core_module::package::ModuleKind;
use serde_json::{Map, Value, json};

/// The `shell` settings with a validated writer of their own.
const WRITABLE_SHELL_KEYS: &[&str] = &[
    "theme.active",
    "theme.mode",
    "i18n.locale",
    "i18n.hour_cycle",
    "i18n.first_day",
    "icons.default_pack",
    "fonts.ui_family",
    "fonts.base_size",
    "fonts.shell_scale",
    "layout.dock_side",
    "layout.banner_position",
    "outputs.mode",
    "outputs.primary",
    "render.backdrop.image",
];

/// A settings write waiting for its commit.
pub(super) struct PendingSetting {
    pub(super) respond: Option<Respond>,
    setting: Setting,
    before: Value,
    /// `None` for an unset.
    wanted: Option<Value>,
}

#[derive(Debug, Clone)]
struct Setting {
    namespace: String,
    key: String,
    instance: Option<String>,
}

/// What a module declares about its settings.
struct Declared {
    backend: bool,
    fields: Map<String, Value>,
}

impl Setting {
    fn from_params(params: &Value) -> Result<Self, RpcError> {
        Ok(Self {
            namespace: protocol::text(params, "namespace")?.to_string(),
            key: protocol::text(params, "key")?.to_string(),
            instance: protocol::optional_text(params, "instance")?.map(str::to_string),
        })
    }

    fn refuse_grants(&self) -> Result<(), RpcError> {
        let section = self.key.split('.').next().unwrap_or_default();
        if self.namespace == SHELL_NAMESPACE && section == SETTINGS_SECTION {
            return Err(RpcError::refused(
                "refused",
                "automation grants are changed by the user only",
            ));
        }
        Ok(())
    }
}

impl Shell {
    pub(super) fn automation_settings_get(&mut self, params: &Value) -> Result<Value, RpcError> {
        protocol::only(params, &["namespace", "key", "instance"])?;
        if protocol::optional_text(params, "key")?.is_some() {
            return self.read_setting(&Setting::from_params(params)?);
        }
        let namespace = protocol::text(params, "namespace")?;
        if namespace == SHELL_NAMESPACE {
            return Ok(json!({ "namespace": namespace, "value": self.readable_shell_settings() }));
        }
        let instance = protocol::optional_text(params, "instance")?;
        let declared = self.declared_settings(namespace)?;
        let mut settings = Map::new();
        for key in declared.fields.keys() {
            let mut record = self.read_setting(&Setting {
                namespace: namespace.to_string(),
                key: key.clone(),
                instance: instance.map(str::to_string),
            })?;
            if let Some(record) = record.as_object_mut() {
                record.retain(|name, _| !matches!(name.as_str(), "namespace" | "key" | "instance"));
            }
            settings.insert(key.clone(), record);
        }
        Ok(json!({ "namespace": namespace, "instance": instance, "settings": settings }))
    }

    /// The effective value of one setting and the layer it comes from.
    fn read_setting(&mut self, setting: &Setting) -> Result<Value, RpcError> {
        setting.refuse_grants()?;
        let shared = SettingsStore::load_from(&self.settings_watch.path).ok();
        let profile = self
            .active_profile_authoring
            .as_ref()
            .and_then(|(_, profile)| profile.get("settings"));
        let layer = |stored_at: &dyn Fn(&Value) -> bool| {
            let held_by = |namespaces: Option<&Value>| {
                namespaces
                    .and_then(|namespaces| namespaces.get(&setting.namespace))
                    .is_some_and(stored_at)
            };
            if held_by(profile) {
                "profile"
            } else if shared
                .as_ref()
                .is_some_and(|shared| stored_at(&shared.namespace(&setting.namespace)))
            {
                "global"
            } else if stored_at(&self.settings_store.namespace(&setting.namespace)) {
                "composition"
            } else {
                "default"
            }
        };
        let mut record = json!({ "namespace": setting.namespace, "key": setting.key });
        if let Some(instance) = &setting.instance {
            record["instance"] = instance.clone().into();
        }

        if setting.namespace == SHELL_NAMESPACE {
            let value = at_path(&self.readable_shell_settings(), &setting.key)
                .cloned()
                .or_else(|| {
                    // Preferences nobody set are left out of the document.
                    WRITABLE_SHELL_KEYS
                        .contains(&setting.key.as_str())
                        .then_some(Value::Null)
                })
                .ok_or_else(|| {
                    RpcError::refused(
                        "not_found",
                        format!("shell has no setting \"{}\"", setting.key),
                    )
                })?;
            record["layer"] = layer(&|stored| at_path(stored, &setting.key).is_some()).into();
            record["value"] = value;
            return Ok(record);
        }

        let declared = self.declared_settings(&setting.namespace)?;
        let schema = declared.fields.get(&setting.key).ok_or_else(|| {
            RpcError::refused(
                "not_found",
                format!(
                    "{} declares no setting \"{}\"",
                    setting.namespace, setting.key
                ),
            )
        })?;
        let stored = self.settings_store.namespace(&setting.namespace);
        let find = |namespace: &Value| -> Option<Value> {
            if declared.backend {
                return namespace.get(&setting.key).cloned();
            }
            let props = namespace.get("props")?;
            setting
                .instance
                .as_ref()
                .and_then(|instance| props.get("instances")?.get(instance)?.get(&setting.key))
                .or_else(|| props.get("global")?.get(&setting.key))
                .cloned()
        };
        let value = find(&stored);
        record["layer"] = layer(&|namespace| find(namespace).is_some()).into();
        if is_secret(&setting.key, schema) {
            record["secret"] = true.into();
            record["set"] = value.is_some().into();
            record["value"] = value.map_or(Value::Null, |_| redacted_secret());
            return Ok(record);
        }
        record["value"] = value
            .or_else(|| schema.get("default").cloned())
            .map_or(Value::Null, |value| without_secrets(schema, value));
        Ok(record)
    }

    fn declared_settings(&self, module_id: &str) -> Result<Declared, RpcError> {
        let unknown = || {
            RpcError::refused(
                "not_found",
                format!("no active module \"{module_id}\" declares settings"),
            )
        };
        let catalog = self.frontend_catalog.snapshot().catalog;
        let frontend = catalog.module(module_id).and_then(|entry| {
            mesh_core_component::props_settings_schema(entry.compiled.component.props.as_ref())
        });
        let (backend, schema) = match frontend {
            Some(schema) => (false, schema),
            None => self
                .installed_module_graph
                .as_ref()
                .and_then(|graph| {
                    graph.settings_schemas().iter().find(|schema| {
                        schema.module_id == module_id
                            && schema.namespace == module_id
                            && schema.source.module_kind == ModuleKind::Backend
                    })
                })
                .map(|schema| (true, schema.schema.clone()))
                .ok_or_else(unknown)?,
        };
        let fields = if schema.get("type").and_then(Value::as_str) == Some("object") {
            schema.get("properties")
        } else {
            Some(&schema)
        };
        Ok(Declared {
            backend,
            fields: fields
                .and_then(Value::as_object)
                .cloned()
                .ok_or_else(unknown)?,
        })
    }

    pub(super) fn automation_settings_write(
        &mut self,
        client: &str,
        set: bool,
        params: &Value,
    ) -> Result<Reply, RpcError> {
        let known: &[&str] = if set {
            &["namespace", "key", "instance", "value"]
        } else {
            &["namespace", "key", "instance"]
        };
        protocol::only(params, known)?;
        let setting = Setting::from_params(params)?;
        let wanted = match (set, params.get("value")) {
            (true, None | Some(Value::Null)) => {
                return Err(RpcError::params(
                    "\"value\" is required; use settings.unset to remove an override",
                ));
            }
            (true, Some(value)) => Some(value.clone()),
            (false, _) => None,
        };
        let before = self.read_setting(&setting)?;
        let hands_over_secret = match &wanted {
            Some(value) if setting.namespace != SHELL_NAMESPACE => {
                let declared = self.declared_settings(&setting.namespace)?;
                let schema = declared.fields.get(&setting.key).unwrap_or(&Value::Null);
                holds_marker(&without_secrets(schema, value.clone()))
            }
            _ => false,
        };
        if before["secret"] == true || holds_marker(&before["value"]) || hands_over_secret {
            return Err(RpcError::refused(
                "refused",
                "a secret setting is changed by the user only",
            ));
        }
        if self.is_protected_module(&setting.namespace) {
            return Err(RpcError::refused(
                "protected_surface",
                format!(
                    "the settings of \"{}\" are reserved for the user",
                    setting.namespace
                ),
            ));
        }
        let request = if setting.namespace == SHELL_NAMESPACE {
            shell_setting_request(&setting.key, wanted.as_ref())?
        } else if self.declared_settings(&setting.namespace)?.backend {
            let Some(value) = wanted.clone() else {
                return Err(RpcError::refused(
                    "refused",
                    "a provider setting has no unset; set its default value instead",
                ));
            };
            CoreRequest::SetProviderSetting {
                module_id: setting.namespace.clone(),
                field: setting.key.clone(),
                value,
            }
        } else {
            let (module_id, prop) = (setting.namespace.clone(), setting.key.clone());
            let instance_id = setting.instance.clone();
            match wanted.clone() {
                Some(value) => CoreRequest::SetModuleProp {
                    module_id,
                    instance_id,
                    prop,
                    value,
                },
                None => CoreRequest::UnsetModuleProp {
                    module_id,
                    instance_id,
                    prop,
                },
            }
        };
        let call_id = mesh_core_backend::CallId::next().raw();
        let source = automation_source(client);
        self.enqueue_tracked_effect(
            request,
            EffectOrigin {
                module_id: source.clone(),
                runtime_id: source,
            },
            call_id,
        );
        Ok(Reply::Setting(
            call_id,
            PendingSetting {
                respond: None,
                setting,
                before: before["value"].clone(),
                wanted,
            },
        ))
    }

    fn is_protected_module(&self, module_id: &str) -> bool {
        (0..self.components.len()).any(|index| {
            self.components[index].component.id() == module_id && self.is_protected_surface(index)
        })
    }

    pub(super) fn settle_automation_setting(
        &mut self,
        call_id: u64,
        outcome: Result<(), String>,
    ) -> bool {
        let Some(pending) = self.automation.settings_writes.remove(&call_id) else {
            return false;
        };
        let result = outcome
            .map_err(|error| RpcError::refused("refused", error))
            .and_then(|()| self.read_setting(&pending.setting))
            .and_then(|record| {
                // Several typed writers log an unusable value and report
                // success, so an unchanged setting is a refusal.
                let ignored = pending.wanted.as_ref().is_some_and(|wanted| {
                    record["value"] == pending.before && record["value"] != *wanted
                });
                if ignored {
                    return Err(RpcError::refused(
                        "refused",
                        format!(
                            "the shell did not accept this value for {}.{}",
                            pending.setting.namespace, pending.setting.key
                        ),
                    ));
                }
                Ok(record)
            });
        if let Some(respond) = pending.respond {
            self.automation.after_render.push((respond, result));
        }
        true
    }
}

fn at_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(value, |value, part| value.get(part))
}

fn shell_setting_request(key: &str, value: Option<&Value>) -> Result<CoreRequest, RpcError> {
    let required = || {
        value.ok_or_else(|| {
            RpcError::refused(
                "refused",
                format!("shell.{key} cannot be unset; set another value"),
            )
        })
    };
    let text = || {
        required()?
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| RpcError::params("\"value\" must be a string"))
    };
    let optional_text = || value.map(|_| text()).transpose();
    let number = || {
        required()?
            .as_u64()
            .and_then(|number| u32::try_from(number).ok())
            .ok_or_else(|| RpcError::params("\"value\" must be a positive whole number"))
    };
    Ok(match key {
        "theme.active" => CoreRequest::SetTheme {
            theme_id: text()?,
            scope: None,
        },
        "theme.mode" => CoreRequest::SetThemeMode { mode: text()? },
        "i18n.locale" => CoreRequest::SetLocale { locale: text()? },
        "i18n.first_day" => {
            let first_day = optional_text()?;
            if let Some(value) = first_day.as_deref()
                && mesh_core_locale::WeekStart::parse(value).is_none()
            {
                return Err(RpcError::params("expected monday, sunday or saturday"));
            }
            CoreRequest::SetFirstDay { first_day }
        }
        "i18n.hour_cycle" => CoreRequest::SetHourCycle {
            hour_cycle: optional_text()?,
        },
        "icons.default_pack" => CoreRequest::SetIconTheme { theme_id: text()? },
        "fonts.ui_family" => CoreRequest::SetFontFamily { family: text()? },
        "fonts.base_size" => CoreRequest::SetFontSize { size: number()? },
        "fonts.shell_scale" => CoreRequest::SetShellScale { scale: number()? },
        "layout.dock_side" | "layout.banner_position" => CoreRequest::SetLayoutPreference {
            key: key.trim_start_matches("layout.").into(),
            value: optional_text()?,
            scope: "global".into(),
        },
        "outputs.mode" | "outputs.primary" => CoreRequest::SetOutputPreference {
            key: key.trim_start_matches("outputs.").into(),
            value: optional_text()?,
            scope: None,
        },
        "render.backdrop.image" => CoreRequest::SetBackdropImage { path: text()? },
        _ => {
            return Err(RpcError::refused(
                "refused",
                format!(
                    "shell.{key} cannot be written by automation; writable: {}",
                    WRITABLE_SHELL_KEYS.join(", ")
                ),
            ));
        }
    })
}

/// Whether a setting's value must stay in the shell: its schema says so, or
/// its name does where the author forgot to.
fn is_secret(key: &str, schema: &Value) -> bool {
    const NAMES: &[&str] = &[
        "password",
        "passphrase",
        "secret",
        "token",
        "api_key",
        "apikey",
        "private_key",
        "access_key",
        "credential",
        "credentials",
    ];
    let key = key.to_ascii_lowercase().replace('-', "_");
    schema.get("secret") == Some(&Value::Bool(true))
        || schema.get("writeOnly") == Some(&Value::Bool(true))
        || schema.get("format").and_then(Value::as_str) == Some("password")
        || NAMES.iter().any(|name| {
            key == *name
                || key
                    .strip_suffix(name)
                    .is_some_and(|prefix| prefix.ends_with('_'))
        })
}

/// `value` with [`redacted_secret`] in place of what its schema marks secret at
/// any depth. Object fields the schema does not describe are kept unless their
/// name marks them.
fn without_secrets(schema: &Value, value: Value) -> Value {
    if is_secret("", schema) && !value.is_null() {
        return redacted_secret();
    }
    match value {
        Value::Object(fields) => {
            let properties = schema.get("properties");
            let additional = schema.get("additionalProperties");
            Value::Object(
                fields
                    .into_iter()
                    .map(|(key, value)| {
                        let field = properties
                            .and_then(|properties| properties.get(&key))
                            .or(additional)
                            .unwrap_or(&Value::Null);
                        let value = if is_secret(&key, field) && !value.is_null() {
                            redacted_secret()
                        } else {
                            without_secrets(field, value)
                        };
                        (key, value)
                    })
                    .collect(),
            )
        }
        Value::Array(items) => {
            let item = schema.get("items").unwrap_or(&Value::Null);
            Value::Array(
                items
                    .into_iter()
                    .map(|value| without_secrets(item, value))
                    .collect(),
            )
        }
        value => value,
    }
}

fn holds_marker(value: &Value) -> bool {
    *value == redacted_secret()
        || match value {
            Value::Object(fields) => fields.values().any(holds_marker),
            Value::Array(items) => items.iter().any(holds_marker),
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_recognised_by_schema_and_by_name() {
        assert!(is_secret("key", &json!({ "secret": true })));
        assert!(is_secret("key", &json!({ "writeOnly": true })));
        assert!(is_secret(
            "key",
            &json!({ "type": "string", "format": "password" })
        ));
        assert!(is_secret("api_key", &json!({ "type": "string" })));
        assert!(is_secret("weather-api-key", &json!({ "type": "string" })));
        assert!(!is_secret("tokens", &json!({})) && !is_secret("monkey", &json!({})));
        assert_eq!(
            without_secrets(
                &json!({ "properties": { "inner": { "properties": { "pin": { "secret": true } } } } }),
                json!({ "city": "Kosice", "inner": { "pin": "1234", "unit": "c" }, "token": "t" }),
            ),
            json!({
                "city": "Kosice",
                "inner": { "pin": { "secret": true }, "unit": "c" },
                "token": { "secret": true },
            })
        );
        let list = without_secrets(&json!({ "items": { "secret": true } }), json!(["1234"]));
        assert_eq!(list, json!([{ "secret": true }]));
        assert!(holds_marker(&list) && !holds_marker(&json!({ "secret": false })));
    }

    #[test]
    fn every_writable_shell_key_has_a_request_and_others_are_refused() {
        for key in WRITABLE_SHELL_KEYS {
            let value = if key.ends_with("size") || key.ends_with("scale") {
                json!(14)
            } else if *key == "i18n.first_day" {
                json!("monday")
            } else {
                json!("x")
            };
            assert!(shell_setting_request(key, Some(&value)).is_ok(), "{key}");
        }
        assert!(shell_setting_request("keyboard.bindings", Some(&json!("x"))).is_err());
        assert!(shell_setting_request("theme.mode", None).is_err());
        assert!(shell_setting_request("layout.dock_side", None).is_ok());
        assert!(shell_setting_request("layout.banner_position", None).is_ok());
    }
}

use super::super::element_ref::create_refs_proxy;
use super::super::lookup::{
    degrades_to_unavailable, interface_error_message, lookup_failure_reason, lua_err,
    record_lookup_diagnostic, record_lookup_diagnostic_lua,
};
use super::super::proxy::{create_event_channel, create_interface_proxy, create_module_event_declaration};
use super::super::{PublishedEvent, ScriptError, ScriptInterfaceImport};
use super::*;
use crate::host_api::{HostApiManifest, InterfaceProxy};
use crate::operation::OperationRegistry;
use mesh_core_locale::{
    format_date, format_duration, format_month, format_number_value, format_percent, format_time,
    format_weekday, normalize_locale_tag, to_lowercase, to_uppercase,
};
use mlua::{Error as LuaError, LuaSerdeExt, Table, Value as LuaValue, Variadic};
use serde_json::Value;
use std::sync::{Arc, atomic::Ordering};

fn lua_number(value: LuaValue) -> mlua::Result<f64> {
    let value = match value {
        LuaValue::Integer(value) => value as f64,
        LuaValue::Number(value) => value,
        LuaValue::String(value) => value
            .to_str()?
            .parse::<f64>()
            .map_err(|_| LuaError::external("expected a finite number"))?,
        _ => return Err(LuaError::external("expected a number")),
    };
    if value.is_finite() {
        Ok(value)
    } else {
        Err(LuaError::external("expected a finite number"))
    }
}

fn lua_number_string(value: LuaValue) -> mlua::Result<String> {
    match value {
        LuaValue::Integer(value) => Ok(value.to_string()),
        LuaValue::Number(value) => {
            if !value.is_finite() {
                return Err(LuaError::external("expected a finite number"));
            }
            Ok(value.to_string())
        }
        LuaValue::String(value) => {
            let value = value.to_str()?.to_string();
            value
                .parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
                .map(|_| value)
                .ok_or_else(|| LuaError::external("expected a finite number"))
        }
        _ => Err(LuaError::external("expected a number")),
    }
}

fn lua_timestamp(value: LuaValue) -> mlua::Result<i64> {
    let value = lua_number(value)?;
    if value.fract() != 0.0 || value < i64::MIN as f64 || value > i64::MAX as f64 {
        return Err(LuaError::external(
            "date timestamp must be an integral Unix timestamp",
        ));
    }
    Ok(value as i64)
}

impl ScriptContext {
    pub(super) fn install_host_api(&mut self, target: &mlua::Table) -> Result<(), ScriptError> {
        let globals = target;
        globals
            .set("self", self.current_self_table()?)
            .map_err(lua_err)?;
        self.install_module_api(globals)?;

        let mesh = self.lua().create_table().map_err(lua_err)?;
        let mesh_core_service = self.lua().create_table().map_err(lua_err)?;
        let mesh_core_events = self.lua().create_table().map_err(lua_err)?;
        let mesh_ui_api = self.lua().create_table().map_err(lua_err)?;
        let mesh_log = self.lua().create_table().map_err(lua_err)?;
        let mesh_popover = self.lua().create_table().map_err(lua_err)?;
        let mesh_locale = self.lua().create_table().map_err(lua_err)?;
        let mesh_clock = self.lua().create_table().map_err(lua_err)?;
        let manifest = HostApiManifest::from_capabilities(&self.capabilities);

        self.install_events_api(&mesh_core_events)?;
        self.install_ui_api(globals, &mesh_ui_api)?;
        self.install_locale_api(
            &mesh_locale,
            manifest.has_locale_read,
            manifest.has_locale_write,
        )?;
        self.install_clock_api(&mesh_clock)?;
        self.install_log_api(&mesh_log)?;
        self.install_popover_api(&mesh_popover)?;
        self.install_task_api(globals)?;
        self.install_effect_api(globals)?;
        self.install_computed_api(globals)?;
        self.install_collection_api(&mesh).map_err(lua_err)?;
        self.install_shell_api(&mesh)?;

        let grants = self.capabilities.clone();
        mesh_core_service
            .set(
                "has_capability",
                self.lua()
                    .create_function(move |_, name: String| {
                        Ok(grants.is_granted(&mesh_core_capability::Capability::new(name)))
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)?;
        mesh.set("service", mesh_core_service).map_err(lua_err)?;
        mesh.set("events", mesh_core_events).map_err(lua_err)?;
        mesh.set("ui", mesh_ui_api).map_err(lua_err)?;
        mesh.set("log", mesh_log).map_err(lua_err)?;
        mesh.set("popover", mesh_popover).map_err(lua_err)?;
        mesh.set("locale", mesh_locale).map_err(lua_err)?;
        mesh.set("clock", mesh_clock).map_err(lua_err)?;
        mesh.set(
            "json",
            crate::json::create_json_library(self.lua()).map_err(lua_err)?,
        )
        .map_err(lua_err)?;
        let mesh_for_require = mesh.clone();
        globals.set("mesh", mesh).map_err(lua_err)?;

        self.install_loader_api(globals, &mesh_for_require, &manifest)?;
        // Template expressions run in a separate Luau environment from the
        // component script, so a script-local `local t = import(...)` is not
        // visible to markup such as `title={t("nav.volume")}`. Keep the
        // template helper on the same capability boundary as the explicit
        // `mesh.i18n` import instead of making every component duplicate
        // translated strings into public state.
        if manifest.has_locale_read {
            let i18n = create_i18n_library(
                self.lua(),
                Arc::clone(&self.locale_cell),
                Arc::clone(&self.localized_misses),
            )
            .map_err(lua_err)?;
            let translate = i18n.get::<mlua::Function>("t").map_err(lua_err)?;
            globals.set("t", translate).map_err(lua_err)?;
        }
        self.install_refs_api(globals)?;
        crate::util::make_host_table_strict(self.lua(), &mesh_for_require, "mesh").map_err(lua_err)?;
        Ok(())
    }

    fn install_module_api(&mut self, globals: &mlua::Table) -> Result<(), ScriptError> {
        let module_object = self.lua().create_table().map_err(lua_err)?;
        let module_events = self.lua().create_table().map_err(lua_err)?;
        let module_events_meta = self.lua().create_table().map_err(lua_err)?;
        module_events_meta
            .set(
                "__index",
                self.lua()
                    .create_function(|lua, (table, key): (Table, String)| {
                        let channel = create_event_channel(lua, None, None)?;
                        table.set(key.as_str(), channel.clone())?;
                        Ok(channel)
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)?;
        module_events
            .set_metatable(Some(module_events_meta))
            .map_err(lua_err)?;
        let declare = create_module_event_declaration(
            self.lua(),
            module_events.clone(),
            self.budget.clone(),
        ).map_err(lua_err)?;
        module_object.set("event", declare).map_err(lua_err)?;
        module_object
            .set("events", module_events)
            .map_err(lua_err)?;
        globals.set("module", module_object).map_err(lua_err)
    }

    fn install_events_api(&mut self, mesh_core_events: &Table) -> Result<(), ScriptError> {
        let published_events = Arc::clone(&self.shared_published_events);
        let pending_side_channels = Arc::clone(&self.pending_side_channels);
        let resources = self.budget.clone();
        let module_id = self.module_id.clone();
        let capabilities = self.capabilities.clone();
        let interface_catalog = self.interface_catalog.clone();
        mesh_core_events
            .set(
                "publish",
                self.lua()
                    .create_function(move |lua, (channel, payload): (String, Option<LuaValue>)| {
                        let payload = payload.unwrap_or(LuaValue::Nil);
                        let payload = lua.from_value::<Value>(payload)?;
                        tracing::debug!("{} published event {}", module_id, channel);
                        Self::queue_authorized_event(
                            &published_events,
                            &pending_side_channels,
                            channel,
                            payload,
                            &module_id,
                            &capabilities,
                            &interface_catalog,
                            &resources,
                        )
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)
    }

    fn install_ui_api(
        &mut self,
        _globals: &mlua::Table,
        mesh_ui_api: &Table,
    ) -> Result<(), ScriptError> {
        let pending_redraw = Arc::clone(&self.pending_redraw);
        mesh_ui_api
            .set(
                "request_redraw",
                self.lua()
                    .create_function(move |_lua, ()| {
                        pending_redraw.store(true, Ordering::Release);
                        Ok(())
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)
    }

    fn install_locale_api(
        &mut self,
        mesh_locale: &Table,
        has_locale_read: bool,
        has_locale_write: bool,
    ) -> Result<(), ScriptError> {
        if has_locale_read {
            let locale_cell = Arc::clone(&self.locale_cell);
            mesh_locale
                .set(
                    "current",
                    self.lua()
                        .create_function(move |_lua, ()| {
                            Ok(locale_cell.lock().unwrap().resolver.locale().to_string())
                        })
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;

            let locale_cell_for_is = Arc::clone(&self.locale_cell);
            mesh_locale
                .set(
                    "is",
                    self.lua()
                        .create_function(move |_lua, tag: String| {
                            let tag = normalize_locale_tag(&tag).map_err(LuaError::external)?;
                            let cell = locale_cell_for_is.lock().unwrap();
                            let active = cell.resolver.locale();
                            Ok(active == tag
                                || active
                                    .strip_prefix(tag.as_str())
                                    .is_some_and(|suffix| suffix.starts_with('-')))
                        })
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;

            let locale_cell_for_number = Arc::clone(&self.locale_cell);
            mesh_locale
                .set(
                    "format_number",
                    self.lua()
                        .create_function(move |_lua, value: LuaValue| {
                            let value = lua_number_string(value)?;
                            let locale = locale_cell_for_number
                                .lock()
                                .unwrap()
                                .resolver
                                .locale()
                                .to_string();
                            format_number_value(&locale, &value)
                                .map_err(|error| LuaError::external(error.to_string()))
                        })
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;

            let locale_cell_for_date = Arc::clone(&self.locale_cell);
            mesh_locale
                .set(
                    "format_date",
                    self.lua()
                        .create_function(
                            move |_lua, (timestamp, style): (LuaValue, Option<String>)| {
                                let timestamp = lua_timestamp(timestamp)?;
                                let style = style.unwrap_or_else(|| "short".into());
                                let locale = locale_cell_for_date
                                    .lock()
                                    .unwrap()
                                    .resolver
                                    .locale()
                                    .to_string();
                                format_date(&locale, timestamp, &style)
                                    .map_err(|error| LuaError::external(error.to_string()))
                            },
                        )
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;

            mesh_locale
                .set(
                    "first_day",
                    self.lua()
                        .create_function(|_lua, ()| Ok(mesh_core_locale::week_start().as_str()))
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;

            let locale_cell_for_cycle = Arc::clone(&self.locale_cell);
            mesh_locale
                .set(
                    "hour_cycle",
                    self.lua()
                        .create_function(move |_lua, ()| {
                            let locale = locale_cell_for_cycle
                                .lock()
                                .unwrap()
                                .resolver
                                .locale()
                                .to_string();
                            mesh_core_locale::effective_hour_cycle(&locale)
                                .map(|cycle| cycle.as_str())
                                .map_err(|error| LuaError::external(error.to_string()))
                        })
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;

            let locale_cell_for_time = Arc::clone(&self.locale_cell);
            mesh_locale
                .set(
                    "format_time",
                    self.lua()
                        .create_function(
                            move |_lua, (timestamp, style): (LuaValue, Option<String>)| {
                                let timestamp = lua_timestamp(timestamp)?;
                                let style = style.unwrap_or_else(|| "short".into());
                                let locale = locale_cell_for_time
                                    .lock()
                                    .unwrap()
                                    .resolver
                                    .locale()
                                    .to_string();
                                format_time(&locale, timestamp, &style)
                                    .map_err(|error| LuaError::external(error.to_string()))
                            },
                        )
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;

            type NameFormatter =
                fn(&str, i64, &str) -> Result<String, mesh_core_locale::LocaleFormatError>;
            let name_formatters: [(&str, NameFormatter); 2] = [
                ("format_weekday", format_weekday),
                ("format_month", format_month),
            ];
            for (name, format_name) in name_formatters {
                let locale_cell = Arc::clone(&self.locale_cell);
                mesh_locale
                    .set(
                        name,
                        self.lua()
                            .create_function(
                                move |_lua, (timestamp, style): (LuaValue, Option<String>)| {
                                    let timestamp = lua_timestamp(timestamp)?;
                                    let style = style.unwrap_or_else(|| "long".into());
                                    let locale =
                                        locale_cell.lock().unwrap().resolver.locale().to_string();
                                    format_name(&locale, timestamp, &style)
                                        .map_err(|error| LuaError::external(error.to_string()))
                                },
                            )
                            .map_err(lua_err)?,
                    )
                    .map_err(lua_err)?;
            }

            type CaseMapper = fn(&str, &str) -> Result<String, mesh_core_locale::LocaleFormatError>;
            let case_mappers: [(&str, CaseMapper); 2] =
                [("upper", to_uppercase), ("lower", to_lowercase)];
            for (name, map_case) in case_mappers {
                let locale_cell = Arc::clone(&self.locale_cell);
                mesh_locale
                    .set(
                        name,
                        self.lua()
                            .create_function(move |_lua, text: mlua::String| {
                                let text = text.to_string_lossy();
                                let locale =
                                    locale_cell.lock().unwrap().resolver.locale().to_string();
                                map_case(&locale, &text)
                                    .map_err(|error| LuaError::external(error.to_string()))
                            })
                            .map_err(lua_err)?,
                    )
                    .map_err(lua_err)?;
            }

            let locale_cell_for_percent = Arc::clone(&self.locale_cell);
            mesh_locale
                .set(
                    "format_percent",
                    self.lua()
                        .create_function(move |_lua, value: LuaValue| {
                            let value = lua_number_string(value)?;
                            let locale = locale_cell_for_percent
                                .lock()
                                .unwrap()
                                .resolver
                                .locale()
                                .to_string();
                            format_percent(&locale, &value)
                                .map_err(|error| LuaError::external(error.to_string()))
                        })
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;

            let locale_cell_for_duration = Arc::clone(&self.locale_cell);
            mesh_locale
                .set(
                    "format_duration",
                    self.lua()
                        .create_function(move |_lua, value: LuaValue| {
                            let value = lua_number(value)?;
                            let locale = locale_cell_for_duration
                                .lock()
                                .unwrap()
                                .resolver
                                .locale()
                                .to_string();
                            format_duration(&locale, value)
                                .map_err(|error| LuaError::external(error.to_string()))
                        })
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;

            mesh_locale
                .set(
                    "truncate",
                    self.lua()
                        .create_function(move |_lua, (text, max_graphemes): (mlua::String, isize)| {
                            let text = text.to_string_lossy();
                            Ok(super::helpers::truncate_graphemes(&text, max_graphemes))
                        })
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;

            let locale_cell_for_capitalize = Arc::clone(&self.locale_cell);
            mesh_locale
                .set(
                    "capitalize",
                    self.lua()
                        .create_function(move |_lua, text: mlua::String| {
                            let text = text.to_string_lossy();
                            if text.is_empty() {
                                return Ok(String::new());
                            }
                            let boundaries = super::helpers::grapheme_boundaries(&text);
                            let split = boundaries.get(1).copied().unwrap_or(text.len());
                            let locale = locale_cell_for_capitalize
                                .lock()
                                .unwrap()
                                .resolver
                                .locale()
                                .to_string();
                            let head = to_uppercase(&locale, &text[..split])
                                .map_err(|error| LuaError::external(error.to_string()))?;
                            Ok(format!("{head}{}", &text[split..]))
                        })
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;
        }

        if has_locale_write {
            let queue = self.shell_effects.clone();
            mesh_locale
                .set(
                    "set",
                    self.lua()
                        .create_function(move |_lua, locale: String| {
                            if locale.is_empty() {
                                return Err(LuaError::external(
                                    "mesh.locale.set expects a non-empty locale",
                                ));
                            }
                            queue.push(mesh_core_frontend_abi::FrontendEffect::SetLocale { locale })
                        })
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;
            let queue = self.shell_effects.clone();
            mesh_locale
                .set(
                    "set_first_day",
                    self.lua()
                        .create_function(move |_lua, first_day: Option<String>| {
                            if let Some(value) = first_day.as_deref()
                                && mesh_core_locale::WeekStart::parse(value).is_none()
                            {
                                return Err(LuaError::external(
                                    "mesh.locale.set_first_day expects monday, sunday, saturday or nil",
                                ));
                            }
                            queue.push(mesh_core_frontend_abi::FrontendEffect::SetFirstDay {
                                first_day,
                            })
                        })
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;
            let queue = self.shell_effects.clone();
            mesh_locale
                .set(
                    "set_hour_cycle",
                    self.lua()
                        .create_function(move |_lua, hour_cycle: Option<String>| {
                            if let Some(value) = hour_cycle.as_deref()
                                && mesh_core_locale::HourCycle::parse(value).is_none()
                            {
                                return Err(LuaError::external(
                                    "mesh.locale.set_hour_cycle expects \"h12\", \"h23\" or nil",
                                ));
                            }
                            queue.push(mesh_core_frontend_abi::FrontendEffect::SetHourCycle {
                                hour_cycle,
                            })
                        })
                        .map_err(lua_err)?,
                )
                .map_err(lua_err)?;
        }

        Ok(())
    }

    fn install_log_api(&mut self, mesh_log: &Table) -> Result<(), ScriptError> {
        let resources = self.budget.clone();
        let module_id = self.module_id.clone();
        let resources_for_info = resources.clone();
        mesh_log
            .set(
                "info",
                self.lua()
                    .create_function(move |_lua, message: String| {
                        resources_for_info
                            .reserve_output(message.len())
                            .map_err(LuaError::external)?;
                        tracing::info!("{}: {}", module_id, message);
                        Ok(())
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)?;
        let module_id = self.module_id.clone();
        let resources_for_warn = resources.clone();
        mesh_log
            .set(
                "warn",
                self.lua()
                    .create_function(move |_lua, message: String| {
                        resources_for_warn
                            .reserve_output(message.len())
                            .map_err(LuaError::external)?;
                        tracing::warn!("{}: {}", module_id, message);
                        Ok(())
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)?;
        let module_id = self.module_id.clone();
        let resources_for_error = resources;
        mesh_log
            .set(
                "error",
                self.lua()
                    .create_function(move |_lua, message: String| {
                        resources_for_error
                            .reserve_output(message.len())
                            .map_err(LuaError::external)?;
                        tracing::error!("{}: {}", module_id, message);
                        Ok(())
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)
    }

    fn install_popover_api(&mut self, mesh_popover: &Table) -> Result<(), ScriptError> {
        let granted = self
            .capabilities
            .is_granted(&mesh_core_capability::Capability::new(
                super::shell_api::SHELL_SURFACE_CAPABILITY,
            ));
        let queue = self.shell_effects.clone();
        mesh_popover
            .set(
                "activate",
                self.lua()
                    .create_function(move |_lua, args: Variadic<LuaValue>| {
                        let Some(LuaValue::String(surface_id)) = args.first() else {
                            return Err(LuaError::external(
                                "mesh.popover.activate expects a surface id",
                            ));
                        };
                        if !granted {
                            return Err(LuaError::external(ScriptError::CapabilityDenied(
                                "mesh.popover.activate requires the shell.surface capability"
                                    .into(),
                            )));
                        }
                        let surface_id = surface_id.to_str()?.to_string();
                        queue.push(super::shell_api::activate_popover_effect(
                            surface_id,
                            args.get(1),
                            args.get(2),
                        )?)
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)?;

        let queue = self.shell_effects.clone();
        let mounted_for_hide = Arc::clone(&self.mounted_surfaces);
        mesh_popover
            .set(
                "hide",
                self.lua()
                    .create_function(move |lua, args: Variadic<LuaValue>| {
                        let Some(LuaValue::String(surface_id)) = args.first() else {
                            return Err(LuaError::external(
                                "mesh.popover.hide expects a surface id",
                            ));
                        };
                        if !granted {
                            return Err(LuaError::external(ScriptError::CapabilityDenied(
                                "mesh.popover.hide requires the shell.surface capability".into(),
                            )));
                        }
                        let surface_id = surface_id.to_str()?.to_string();
                        if let Some(mounted) = mounted_for_hide.lock().unwrap().as_ref()
                            && !mounted.contains(&surface_id)
                        {
                            return Ok((
                                LuaValue::Boolean(false),
                                LuaValue::String(lua.create_string("missing_surface")?),
                            ));
                        }
                        queue.push(super::shell_api::hide_popover_effect(
                            surface_id,
                            args.get(1),
                        )?)?;
                        Ok((LuaValue::Boolean(true), LuaValue::Nil))
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)
    }

    fn install_clock_api(&mut self, mesh_clock: &Table) -> Result<(), ScriptError> {
        let clock_reads_sec = Arc::clone(&self.clock_reads);
        mesh_clock
            .set(
                "second",
                self.lua()
                    .create_function(move |_lua, ()| {
                        if let Some(reads) = clock_reads_sec.lock().unwrap().as_mut() {
                            reads.0 = true;
                        }
                        Ok(super::helpers::current_unix_second())
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)?;

        let clock_reads_min = Arc::clone(&self.clock_reads);
        mesh_clock
            .set(
                "minute",
                self.lua()
                    .create_function(move |_lua, ()| {
                        if let Some(reads) = clock_reads_min.lock().unwrap().as_mut() {
                            reads.1 = true;
                        }
                        Ok(super::helpers::current_unix_minute())
                    })
                    .map_err(lua_err)?,
            )
            .map_err(lua_err)
    }

    fn queue_authorized_event(
        published_events: &Arc<std::sync::Mutex<Vec<PublishedEvent>>>,
        pending_side_channels: &Arc<std::sync::atomic::AtomicBool>,
        channel: String,
        payload: Value,
        module_id: &str,
        capabilities: &mesh_core_capability::CapabilitySet,
        interface_catalog: &mesh_core_service::ResolvedServiceCatalog,
        resources: &crate::policy::ResourceBudget,
    ) -> Result<(), LuaError> {
        OperationRegistry::builtin()
            .authorize_event_with_catalog(
                &channel,
                &payload,
                module_id,
                capabilities,
                interface_catalog,
            )
            .map_err(|rejection| {
                LuaError::external(ScriptError::OperationRejected(rejection.to_string()))
            })?;
        // Size of `{"channel":<channel>,"payload":<payload>}` without building it.
        let output_bytes = r#"{"channel":,"payload":}"#.len()
            + mesh_core_runtime::json_encoded_len(&serde_json::Value::from(channel.as_str()))
            + mesh_core_runtime::json_encoded_len(&payload);
        crate::operation::reserve_side_effect(resources, output_bytes)
            .map_err(LuaError::external)?;
        pending_side_channels.store(true, Ordering::Release);
        published_events.lock().unwrap().push(PublishedEvent {
            channel,
            payload,
            source_module_id: module_id.to_string(),
            source_capabilities: capabilities.clone(),
            call_id: None,
            source_instance_id: None,
        });
        Ok(())
    }

    fn install_loader_api(
        &mut self,
        globals: &mlua::Table,
        mesh_for_require: &Table,
        manifest: &HostApiManifest,
    ) -> Result<(), ScriptError> {
        let interface_catalog = self.interface_catalog.clone();
        let allowed_interfaces = manifest.interface_capabilities.clone();
        let has_theme_read = manifest.has_theme_read;
        let has_locale_read = manifest.has_locale_read;
        let has_locale_write = manifest.has_locale_write;
        let published_events = Arc::clone(&self.shared_published_events);
        let pending_side_channels = Arc::clone(&self.pending_side_channels);
        let resources = self.budget.clone();
        let tracked_service_fields = Arc::clone(&self.tracked_service_fields);
        let subscribed_interface_events = Arc::clone(&self.subscribed_interface_events);
        let service_context_state = Arc::clone(&self.service_context_state);
        let module_id_for_require = self.module_id.clone();
        let instance_id_for_require = self.instance_id.clone();
        let capabilities_for_require = self.capabilities.clone();
        let service_call_completions = Arc::clone(&self.service_call_completions);
        let diagnostics_for_require = Arc::clone(&self.shared_diagnostics);
        let pending_diagnostics_for_require = Arc::clone(&self.pending_side_channels);
        let optional_interfaces_for_require = Arc::clone(&self.optional_interfaces);
        let locale_cell = Arc::clone(&self.locale_cell);
        let localized_misses = Arc::clone(&self.localized_misses);
        // The per-instance _ENV is the channel-registry scope so interface event
        // channels stay private when components share one thread VM.
        let scope_for_require = globals.clone();
        let mesh_for_require = mesh_for_require.clone();
        let luau_libraries = Arc::clone(&self.luau_libraries);
        let library_cache = self.lua().create_table().map_err(lua_err)?;
        let require = self
            .lua()
            .create_function(move |lua, module: String| {
                if module == "@mesh/i18n" || module == "mesh.i18n" {
                    if !has_locale_read {
                        return Err(record_lookup_diagnostic_lua(
                            &diagnostics_for_require,
                            &pending_diagnostics_for_require,
                            &module_id_for_require,
                            "mesh.i18n",
                            None,
                            "capability denied",
                            ScriptError::CapabilityDenied("mesh.i18n".to_string()),
                        ));
                    }
                    return create_i18n_library(
                        lua,
                        Arc::clone(&locale_cell),
                        Arc::clone(&localized_misses),
                    )
                    .map(LuaValue::Table);
                }

                if module == "mesh.locale" && !(has_locale_read || has_locale_write) {
                    return Err(record_lookup_diagnostic_lua(
                        &diagnostics_for_require,
                        &pending_diagnostics_for_require,
                        &module_id_for_require,
                        "mesh.locale",
                        None,
                        "capability denied",
                        ScriptError::CapabilityDenied("mesh.locale".to_string()),
                    ));
                }

                if let Some(host_api) = resolve_host_api(&mesh_for_require, &module)? {
                    return Ok(LuaValue::Table(host_api));
                }

                if luau_libraries.is_component(&module) {
                    let definition = lua.create_table()?;
                    definition.set("__mesh_component_definition", true)?;
                    definition.set("source", module.as_str())?;
                    return Ok(LuaValue::Table(definition));
                }

                if let Some(library) = super::libraries::require_library(
                    lua,
                    &luau_libraries,
                    &library_cache,
                    &scope_for_require,
                    &module,
                ) {
                    return library;
                }
                if super::libraries::is_library_path_specifier(&module) {
                    return Err(mlua::Error::external(ScriptError::LuaError(format!(
                        "require {module}: no Luau library with that namespace; declare the \
                         library module in mesh.uses.modules"
                    ))));
                }

                if is_component_definition_specifier(&module) {
                    let definition = lua.create_table()?;
                    definition.set("__mesh_component_definition", true)?;
                    definition.set("source", module.as_str())?;
                    return Ok(LuaValue::Table(definition));
                }

                let mut module_name = module.as_str();
                let mut version = None;
                if let Some((left, right)) = module.rsplit_once('@') {
                    if left.starts_with("mesh.") {
                        module_name = left;
                        version = Some(right.to_string());
                    }
                }

                let interface = if module_name.starts_with("mesh.") {
                    module_name.to_string()
                } else {
                    return Err(mlua::Error::external(ScriptError::LuaError(format!(
                        "unsupported require: {module}"
                    ))));
                };

                let canonical = InterfaceProxy::canonical_name(&interface);
                let resolution = interface_catalog.resolve(&canonical, version.as_deref());
                let authorized = resolution.contract.as_ref().map_or_else(
                    || {
                        canonical == "mesh.theme" && has_theme_read
                            || canonical == "mesh.locale" && has_locale_read
                            || allowed_interfaces.contains(&canonical)
                            || !canonical.starts_with("mesh.")
                    },
                    |contract| {
                        InterfaceProxy::can_access_contract(&capabilities_for_require, contract)
                    },
                );
                if canonical.starts_with("mesh.") && !authorized {
                    return Err(record_lookup_diagnostic_lua(
                        &diagnostics_for_require,
                        &pending_diagnostics_for_require,
                        &module_id_for_require,
                        &canonical,
                        version.as_deref(),
                        "capability denied",
                        ScriptError::CapabilityDenied(canonical.clone()),
                    ));
                }
                if resolution.provider.is_none()
                    && !optional_interfaces_for_require.contains(&canonical)
                    && !degrades_to_unavailable(&interface_catalog, &resolution)
                {
                    let reason = lookup_failure_reason(&interface_catalog, &resolution);
                    return Err(record_lookup_diagnostic_lua(
                        &diagnostics_for_require,
                        &pending_diagnostics_for_require,
                        &module_id_for_require,
                        &canonical,
                        version.as_deref(),
                        &reason,
                        ScriptError::InterfaceUnavailable(interface_error_message(
                            &canonical,
                            version.as_deref(),
                        )),
                    ));
                }

                let proxy = create_interface_proxy(
                    lua,
                    &scope_for_require,
                    resolution,
                    module_id_for_require.clone(),
                    instance_id_for_require.clone(),
                    capabilities_for_require.clone(),
                    Arc::clone(&service_context_state),
                    Arc::clone(&service_call_completions),
                    Arc::clone(&tracked_service_fields),
                    Arc::clone(&subscribed_interface_events),
                    Arc::clone(&published_events),
                    Arc::clone(&pending_side_channels),
                    resources.clone(),
                )?;
                Ok(LuaValue::Table(proxy))
            })
            .map_err(lua_err)?;
        globals.set("require", require.clone()).map_err(lua_err)?;

        // `import(spec, ...names)` is the named-import companion to `require`:
        // it resolves the module through the very same `require` resolver (so
        // resolution and reactive field-tracking can never drift) and returns
        // the requested fields as multiple values, mirroring JS named imports.
        //
        //   local i18n = require("mesh.i18n")          -- default import
        //   local t, plural = import("mesh.i18n", "t", "plural")  -- named
        //   local translate = import("mesh.i18n", "t") -- rename freely
        //
        // With no names it is equivalent to `require` (returns the module).
        // Reading `module[name]` goes through the resolved table/proxy's
        // `__index`, so interface-proxy field reads stay tracked exactly as a
        // direct `audio.percent` access would be.
        let import = self
            .lua()
            .create_function(move |_lua, args: Variadic<LuaValue>| {
                let mut iter = args.into_iter();
                let spec = match iter.next() {
                    Some(LuaValue::String(spec)) => spec,
                    _ => {
                        return Err(LuaError::external(ScriptError::LuaError(
                            "import expects a module specifier string as its first argument"
                                .to_string(),
                        )));
                    }
                };

                let module: LuaValue = require.call(spec.clone())?;

                let names: Vec<LuaValue> = iter.collect();
                if names.is_empty() {
                    return Ok(Variadic::from_iter(std::iter::once(module)));
                }

                let LuaValue::Table(table) = &module else {
                    return Err(LuaError::external(ScriptError::LuaError(format!(
                        "import: module {:?} has no named members",
                        spec.to_string_lossy()
                    ))));
                };

                let mut results = Vec::with_capacity(names.len());
                for name in names {
                    let LuaValue::String(key) = name else {
                        return Err(LuaError::external(ScriptError::LuaError(
                            "import: member names must be strings".to_string(),
                        )));
                    };
                    if spec.as_bytes() == b"mesh.locale" {
                        let key_name = key.to_str()?.to_string();
                        let allowed = match key_name.as_str() {
                            "current" | "is" | "format_number" | "format_date"
                            | "format_duration" => has_locale_read,
                            "set" | "set_hour_cycle" | "set_first_day" => has_locale_write,
                            "hour_cycle" | "first_day" => has_locale_read,
                            _ => true,
                        };
                        if !allowed {
                            return Err(LuaError::external(ScriptError::CapabilityDenied(
                                format!("mesh.locale.{key_name}"),
                            )));
                        }
                    }
                    results.push(table.get::<LuaValue>(key)?);
                }
                Ok(Variadic::from_iter(results))
            })
            .map_err(lua_err)?;
        globals.set("import", import).map_err(lua_err)?;
        Ok(())
    }

    fn install_refs_api(&mut self, globals: &mlua::Table) -> Result<(), ScriptError> {
        // `refs.<name>` is a live element-node reference: geometry/state fields
        // read lazily from the latest surface snapshot and methods (`focus`,
        // `blur`, …) enqueue element actions against the real widget tree.
        let refs_proxy = create_refs_proxy(
            self.lua(),
            Arc::clone(&self.shared_element_metrics),
            Arc::clone(&self.shared_element_actions),
            Arc::clone(&self.pending_side_channels),
            self.budget.clone(),
        )
        .map_err(lua_err)?;
        globals.set("refs", refs_proxy).map_err(lua_err)?;
        Ok(())
    }

    pub(super) fn install_interface_imports(
        &mut self,
        imports: &[ScriptInterfaceImport],
    ) -> Result<(), ScriptError> {
        if imports.is_empty() {
            return Ok(());
        }

        let manifest = HostApiManifest::from_capabilities(&self.capabilities);
        let globals = self.env().clone();
        for import in imports {
            let canonical = InterfaceProxy::canonical_name(&import.interface);
            let resolution = self
                .interface_catalog
                .resolve(&canonical, import.version.as_deref());
            let authorized = resolution.contract.as_ref().map_or_else(
                || {
                    canonical == "mesh.theme" && manifest.has_theme_read
                        || canonical == "mesh.locale" && manifest.has_locale_read
                        || manifest.interface_capabilities.contains(&canonical)
                        || !canonical.starts_with("mesh.")
                },
                |contract| InterfaceProxy::can_access_contract(&self.capabilities, contract),
            );
            if canonical.starts_with("mesh.") && !authorized {
                record_lookup_diagnostic(
                    &self.shared_diagnostics,
                    &self.pending_side_channels,
                    &self.module_id,
                    &canonical,
                    import.version.as_deref(),
                    "capability denied",
                );
                return Err(ScriptError::CapabilityDenied(canonical));
            }
            let absent = resolution.provider.is_none()
                && (self.optional_interfaces.contains(&canonical)
                    || degrades_to_unavailable(&self.interface_catalog, &resolution));
            if resolution.provider.is_none() && !absent {
                let reason = lookup_failure_reason(&self.interface_catalog, &resolution);
                record_lookup_diagnostic(
                    &self.shared_diagnostics,
                    &self.pending_side_channels,
                    &self.module_id,
                    &canonical,
                    import.version.as_deref(),
                    &reason,
                );
                return Err(ScriptError::InterfaceUnavailable(interface_error_message(
                    &canonical,
                    import.version.as_deref(),
                )));
            }

            // An absent service still gets a proxy that reads as unavailable,
            // but it has no provider to bind calls to.
            if !absent {
                let mut shared_interface_bindings = self.shared_interface_bindings.lock().unwrap();
                shared_interface_bindings
                    .bindings
                    .insert(import.alias.clone(), resolution.clone());
                shared_interface_bindings.generation =
                    shared_interface_bindings.generation.wrapping_add(1);
                self.pending_side_channels.store(true, Ordering::Release);
            }
            let proxy = create_interface_proxy(
                self.lua(),
                &globals,
                resolution,
                self.module_id.clone(),
                self.instance_id.clone(),
                self.capabilities.clone(),
                Arc::clone(&self.service_context_state),
                Arc::clone(&self.service_call_completions),
                Arc::clone(&self.tracked_service_fields),
                Arc::clone(&self.subscribed_interface_events),
                Arc::clone(&self.shared_published_events),
                Arc::clone(&self.pending_side_channels),
                self.budget.clone(),
            )
            .map_err(lua_err)?;
            globals.set(import.alias.as_str(), proxy).map_err(lua_err)?;
        }

        Ok(())
    }
}

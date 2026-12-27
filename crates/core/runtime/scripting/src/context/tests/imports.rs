use super::super::*;
use super::common::*;
use mesh_core_capability::CapabilitySet;
use mesh_core_elements::VariableStore;
use mesh_core_locale::{LocaleEngine, TranslationSet};
use serde_json::Value;
use std::collections::HashMap;

#[test]
fn static_prop_literals_match_real_luau_values() {
    use mesh_core_component::{PropValue, parse_prop_declarations};
    let lua = mlua::Lua::new();
    for literal in [
        r#""line\nnext\t\x41\065\u{1f600}""#,
        "[=[\nlong\r\nline]=]",
        "[=[\r\n\rline\n\r\nnext]=]",
        r#"'a\z  \n b'"#,
        r#""\195\169""#,
        r#""\q\e""#,
        "\"a\\\r\nnext\"",
        "\"a\\\nnext\"",
    ] {
        let source = format!("{{ value = {{ type = \"string\", default = {literal} }} }}");
        let declaration = parse_prop_declarations(&source).unwrap();
        let expected = lua
            .load(format!("return {literal}"))
            .eval::<mlua::String>()
            .unwrap_or_else(|error| panic!("{literal:?}: {error}"))
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(
            declaration.props[0].default,
            Some(PropValue::String(expected)),
            "{literal}"
        );
    }
    let invalid = "\"a\\\n\rnext\"";
    assert!(
        lua.load(format!("return {invalid}"))
            .eval::<mlua::String>()
            .is_err()
    );
    assert!(
        parse_prop_declarations(&format!(
            "{{ value = {{ type = \"string\", default = {invalid} }} }}"
        ))
        .is_err()
    );
    for literal in [
        "-0x1f",
        "0b1010",
        "1_000.5",
        ".5",
        "1e-3",
        "0xffffffffffffffff",
    ] {
        let source = format!("{{ value = {{ type = \"number\", default = {literal} }} }}");
        let declaration = parse_prop_declarations(&source).unwrap();
        let expected = lua.load(format!("return {literal}")).eval::<f64>().unwrap();
        assert_eq!(
            declaration.props[0].default,
            Some(PropValue::Number(expected)),
            "{literal}"
        );
    }
}

#[test]
fn component_legacy_import_reaches_luau_as_a_syntax_error() {
    let source = r#"<template><box /></template>
<script lang="luau">
import Legacy from "./legacy.mesh"
</script>"#;
    let component = mesh_core_component::parse_component(source).unwrap();
    assert!(component.imports.is_empty());
    let mut context = ScriptContext::new("@test/legacy-import", CapabilitySet::default()).unwrap();
    let error = context
        .load_script(&component.script.unwrap().source)
        .unwrap_err();
    assert!(matches!(error, ScriptError::LuaError(_)), "{error}");
}

#[test]
fn require_import_installs_proxy() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
function init()
    local audio = require("mesh.audio@>=1.0")
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
}

#[test]
fn explicit_interface_import_installs_proxy_global() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script_with_interface_imports(
        r#"
audio_percent = 0

function init()
    audio_percent = audio.percent or 0
end
"#,
        &[ScriptInterfaceImport {
            alias: "audio".into(),
            interface: "mesh.audio".into(),
            version: Some(">=1.0".into()),
        }],
    )
    .unwrap();
    ctx.apply_service_payload("audio", &serde_json::json!({ "percent": 72 }));
    ctx.call_init().unwrap();

    assert_eq!(
        ctx.interface_bindings
            .get("audio")
            .map(|resolution| resolution.requested.as_str()),
        Some("mesh.audio")
    );
    assert_eq!(ctx.state.get("audio_percent"), Some(serde_json::json!(72)));
    assert!(ctx.tracked_fields_for_service("audio").contains("percent"));
}

#[test]
fn require_imports_interface_proxy() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);

    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
function init()
    local audio = require("mesh.audio")
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
}

#[test]
fn require_resolves_existing_host_api_tables() {
    let caps = CapabilitySet::from_ids(["locale.read"]);
    let mut ctx = ScriptContext::new("@mesh/host-api-test", caps).unwrap();
    ctx.load_script(
        r#"
function init()
    local locale = require("mesh.locale")
    local ui = require("mesh.ui")
    local log = require("mesh.log")
    current_locale = locale.current()
    ui_type = type(ui.request_redraw)
    log_type = type(log.info)
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();

    assert_eq!(
        ctx.state.get("current_locale"),
        Some(serde_json::json!("en"))
    );
    assert_eq!(
        ctx.state.get("ui_type"),
        Some(serde_json::json!("function"))
    );
    assert_eq!(
        ctx.state.get("log_type"),
        Some(serde_json::json!("function"))
    );
}

#[test]
fn locale_host_exposes_locale_aware_formatters() {
    let caps = CapabilitySet::from_ids(["locale.read"]);
    let mut ctx = ScriptContext::new("@mesh/locale-format-test", caps).unwrap();
    let locale = LocaleEngine::new("en-US");
    let translator = locale.module_translator("@mesh/locale-format-test");
    ctx.set_i18n_translator(&translator);
    ctx.load_script(
        r#"
function init()
    local locale = require("mesh.locale")
    number = locale.format_number(1234567.89)
    -- Noon UTC is the same calendar day in every zone from UTC-12 to +11.
    date = locale.format_date(43200, "short")
    percent = locale.format_percent(55)
    time_type = type(locale.format_time(43200))
    duration = locale.format_duration(3675)
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    assert_eq!(
        ctx.state.get("number"),
        Some(serde_json::json!("1,234,567.89"))
    );
    assert_eq!(ctx.state.get("date"), Some(serde_json::json!("1/1/70")));
    assert_eq!(ctx.state.get("percent"), Some(serde_json::json!("55%")));
    assert_eq!(
        ctx.state.get("time_type"),
        Some(serde_json::json!("string"))
    );
    assert_eq!(
        ctx.state.get("duration"),
        Some(serde_json::json!("1 h 1 min"))
    );
}

#[test]
fn weekday_and_month_names_follow_a_locale_switch_inside_effects() {
    let caps = CapabilitySet::from_ids(["locale.read"]);
    let mut ctx = ScriptContext::new("@mesh/locale-names-test", caps).unwrap();
    let english = LocaleEngine::new("en");
    ctx.set_i18n_translator(&english.module_translator("@mesh/locale-names-test"));
    ctx.load_script(
        r#"
local locale = require("mesh.locale")
-- Noon UTC is the same calendar day in every zone from UTC-12 to +11.
local noon = 43200
effect(function()
    weekday = locale.format_weekday(noon)
    weekday_short = locale.format_weekday(noon, "short")
    month = locale.format_month(noon)
    month_short = mesh.locale.format_month(noon, "short")
    badge = locale.upper(weekday_short .. " " .. month_short)
    lowered = mesh.locale.lower("ŠTVRTOK")
end)
function bad_weekday() return locale.format_weekday(noon, "narrow") end
function bad_month() return locale.format_month("yesterday") end
"#,
    )
    .unwrap();

    let read = |ctx: &ScriptContext| {
        [
            "weekday",
            "weekday_short",
            "month",
            "month_short",
            "badge",
            "lowered",
        ]
        .map(|name| ctx.state.get(name).unwrap_or_default())
    };
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(
        read(&ctx),
        ["Thursday", "Thu", "January", "Jan", "THU JAN", "štvrtok"].map(serde_json::Value::from)
    );

    let slovak = LocaleEngine::with_fallback_locale("sk-SK", "en");
    ctx.set_i18n_translator(&slovak.module_translator("@mesh/locale-names-test"));
    assert!(ctx.run_reactive_effects().is_empty());
    assert_eq!(
        read(&ctx),
        ["štvrtok", "št", "január", "jan", "ŠT JAN", "štvrtok"].map(serde_json::Value::from)
    );

    assert!(ctx.call_handler("bad_weekday", &[]).is_err());
    assert!(ctx.call_handler("bad_month", &[]).is_err());
}

#[test]
fn locale_current_reads_the_host_owned_translation_snapshot() {
    let caps = CapabilitySet::from_ids(["locale.read"]);
    let mut ctx = ScriptContext::new("@mesh/locale-test", caps).unwrap();
    let mut locale = LocaleEngine::with_fallback_locale("sk-SK", "en");
    locale.load_module_translations(
        "@mesh/locale-test",
        TranslationSet {
            locale: "en".into(),
            messages: HashMap::from([(String::from("fallback"), String::from("Fallback"))]),
        },
    );
    locale.load_module_translations(
        "@mesh/locale-test",
        TranslationSet {
            locale: "sk-SK".into(),
            messages: HashMap::from([(String::from("greeting"), String::from("Ahoj"))]),
        },
    );
    let translator = locale.module_translator("@mesh/locale-test");
    let snapshot_revision = translator.snapshot_revision();
    ctx.set_i18n_translator(&translator);
    ctx.load_script(
        r#"
current_locale = ""
greeting = ""
fallback = ""
missing = ""
function read_locale()
    local i18n = require("mesh.i18n")
    current_locale = mesh.locale.current()
    greeting = i18n.t("greeting")
    fallback = i18n.t("fallback")
    missing = i18n.t("missing")
end
"#,
    )
    .unwrap();

    // The service payload is a projection for ordinary service consumers; it
    // must not be able to replace the locale/catalog snapshot used by host
    // locale and i18n APIs.
    ctx.apply_service_payload("locale", &serde_json::json!({ "current": "en" }));
    ctx.call_handler("read_locale", &[]).unwrap();
    assert_eq!(
        ctx.state.get("current_locale"),
        Some(serde_json::json!("sk-SK"))
    );
    assert_eq!(ctx.state.get("greeting"), Some(serde_json::json!("Ahoj")));
    assert_eq!(
        ctx.state.get("fallback"),
        Some(serde_json::json!("Fallback"))
    );
    assert_eq!(
        ctx.state.get("missing"),
        Some(serde_json::json!("!!missing"))
    );
    let misses = ctx.drain_localized_misses();
    assert_eq!(misses.len(), 1);
    assert_eq!(misses[0].snapshot_revision, snapshot_revision);
}

#[test]
fn locale_is_matches_active_subtags_and_tracks_snapshot_changes() {
    let caps = CapabilitySet::from_ids(["locale.read"]);
    let mut ctx = ScriptContext::new("@mesh/locale-match-test", caps).unwrap();
    ctx.load_script(
        r#"
local matches = import("mesh.locale", "is")
function check(tag)
    matched = matches(tag)
    direct = mesh.locale.is(tag)
    required = require("mesh.locale").is(tag)
end
"#,
    )
    .unwrap();

    for (active, tag, expected) in [
        ("sk-SK", "sk", true),
        ("sk-SK", "SK-sk", true),
        ("sk-SK", "sk-CZ", false),
        ("sk-SK", "en", false),
        ("sk", "sk-SK", false),
        ("zh-Hant-TW", "zh-Hant", true),
        ("zh-Hant-TW", "zh-Hans", false),
        ("fil", "fi", false),
        ("en", "en", true),
    ] {
        let locale = LocaleEngine::with_fallback_locale(active, "en");
        ctx.set_i18n_translator(&locale.module_translator("@mesh/locale-match-test"));
        ctx.apply_service_payload("locale", &serde_json::json!({ "current": "de" }));
        ctx.call_handler("check", &[serde_json::json!(tag)])
            .unwrap();
        for name in ["matched", "direct", "required"] {
            assert_eq!(
                ctx.state.get(name),
                Some(serde_json::json!(expected)),
                "{name}: {active} against {tag}"
            );
        }
    }

    for invalid in ["", "sk_SK", "sk--SK", "*"] {
        assert!(
            ctx.call_handler("check", &[serde_json::json!(invalid)])
                .is_err()
        );
    }
}

#[test]
fn missing_mesh_member_in_a_component_names_the_member_and_line() {
    let mut ctx = ScriptContext::new("@mesh/strict-mesh-test", CapabilitySet::default()).unwrap();
    ctx.load_script("function go()\n    mesh.sheel.show_surface('x')\nend")
        .unwrap();
    let message = ctx.call_handler("go", &[]).unwrap_err().to_string();
    assert!(message.contains("mesh.sheel does not exist"), "{message}");
    assert!(message.contains("members:") && message.contains("shell"), "{message}");
    assert!(message.contains(":2:"), "{message}");
}

#[test]
fn rawget_probes_an_optional_mesh_member_without_raising() {
    let mut ctx = ScriptContext::new("@mesh/probe-mesh-test", CapabilitySet::default()).unwrap();
    ctx.load_script("probe = type(rawget(mesh, 'no_such_member'))")
        .unwrap();
    assert_eq!(ctx.state.get("probe"), Some(serde_json::json!("nil")));
}

#[test]
fn locale_host_members_are_independently_capability_gated() {
    fn member_types(caps: CapabilitySet) -> (Value, Value, Value) {
        let mut ctx = ScriptContext::new("@mesh/locale-capability-test", caps).unwrap();
        ctx.load_script(
            r#"
current_type = type(mesh.locale.current)
is_type = type(mesh.locale.is)
set_type = type(mesh.locale.set)
"#,
        )
        .unwrap();
        (
            ctx.state.get("current_type").unwrap().clone(),
            ctx.state.get("set_type").unwrap().clone(),
            ctx.state.get("is_type").unwrap().clone(),
        )
    }

    assert_eq!(
        member_types(CapabilitySet::default()),
        (
            serde_json::json!("nil"),
            serde_json::json!("nil"),
            serde_json::json!("nil")
        )
    );

    let read = CapabilitySet::from_ids(["locale.read"]);
    assert_eq!(
        member_types(read),
        (
            serde_json::json!("function"),
            serde_json::json!("nil"),
            serde_json::json!("function")
        )
    );

    let write = CapabilitySet::from_ids(["locale.write"]);
    assert_eq!(
        member_types(write),
        (
            serde_json::json!("nil"),
            serde_json::json!("function"),
            serde_json::json!("nil")
        )
    );
}

#[test]
fn locale_and_i18n_requires_are_denied_without_locale_capabilities() {
    let mut ctx =
        ScriptContext::new("@mesh/locale-capability-test", CapabilitySet::default()).unwrap();
    ctx.load_script(
        r#"
function init()
    i18n_ok = pcall(require, "mesh.i18n")
    locale_ok = pcall(require, "mesh.locale")
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();

    assert_eq!(ctx.state.get("i18n_ok"), Some(serde_json::json!(false)));
    assert_eq!(ctx.state.get("locale_ok"), Some(serde_json::json!(false)));
}

#[test]
fn locale_write_capability_exposes_only_the_write_operation() {
    let caps = CapabilitySet::from_ids(["locale.write"]);
    let mut ctx = ScriptContext::new("@mesh/locale-write-test", caps).unwrap();
    ctx.load_script(
        r#"
function init()
    require("mesh.locale").set("sk")
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();

    assert!(ctx.drain_published_events().is_empty());
    let effects = ctx.drain_shell_effects();
    assert!(
        matches!(
            effects.as_slice(),
            [mesh_core_frontend_abi::FrontendEffect::SetLocale { locale }] if locale == "sk"
        ),
        "{effects:?}"
    );
}

#[test]
fn named_locale_imports_enforce_read_and_write_members() {
    let write = CapabilitySet::from_ids(["locale.write"]);
    let mut write_ctx = ScriptContext::new("@mesh/locale-write-import", write).unwrap();
    write_ctx
        .load_script(
            r#"
function init()
    current_ok = pcall(import, "mesh.locale", "current")
    is_ok = pcall(import, "mesh.locale", "is")
    set_ok = pcall(import, "mesh.locale", "set")
end
"#,
        )
        .unwrap();
    write_ctx.call_init().unwrap();
    assert_eq!(
        write_ctx.state.get("current_ok"),
        Some(serde_json::json!(false))
    );
    assert_eq!(write_ctx.state.get("set_ok"), Some(serde_json::json!(true)));
    assert_eq!(write_ctx.state.get("is_ok"), Some(serde_json::json!(false)));

    let read = CapabilitySet::from_ids(["locale.read"]);
    let mut read_ctx = ScriptContext::new("@mesh/locale-read-import", read).unwrap();
    read_ctx
        .load_script(
            r#"
function init()
    current_ok = pcall(import, "mesh.locale", "current")
    is_ok = pcall(import, "mesh.locale", "is")
    set_ok = pcall(import, "mesh.locale", "set")
end
"#,
        )
        .unwrap();
    read_ctx.call_init().unwrap();
    assert_eq!(
        read_ctx.state.get("current_ok"),
        Some(serde_json::json!(true))
    );
    assert_eq!(read_ctx.state.get("set_ok"), Some(serde_json::json!(false)));
    assert_eq!(read_ctx.state.get("is_ok"), Some(serde_json::json!(true)));
}

#[test]
fn require_resolves_mesh_i18n_library_alias() {
    let caps = CapabilitySet::from_ids(["locale.read"]);
    let mut ctx = ScriptContext::new("@mesh/i18n-test", caps).unwrap();
    ctx.set_i18n_translations(HashMap::from([
        ("nav.volume".into(), "Volume".into()),
        ("7".into(), "Sound level {level}".into()),
    ]));
    ctx.load_script(
        r#"
function init()
    local i18n = require("mesh.i18n")
    label = i18n.t("nav.volume")
    detail = i18n.t(7, {level = 55})
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();

    assert_eq!(ctx.state.get("label"), Some(serde_json::json!("Volume")));
    assert_eq!(
        ctx.state.get("detail"),
        Some(serde_json::json!("Sound level 55"))
    );
    assert!(ctx.drain_localized_misses().is_empty());
}

#[test]
fn missing_i18n_keys_are_visible_and_carry_owner_and_snapshot_metadata() {
    let caps = CapabilitySet::from_ids(["locale.read"]);
    let mut ctx = ScriptContext::new("@mesh/i18n-miss", caps).unwrap();
    ctx.set_i18n_translations(HashMap::new());
    ctx.load_script(
        r#"
function init()
    label = import("mesh.i18n", "t")("nav.missing")
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();

    assert_eq!(
        ctx.state.get("label"),
        Some(serde_json::json!("!!nav.missing"))
    );
    let misses = ctx.drain_localized_misses();
    assert_eq!(misses.len(), 1);
    assert_eq!(misses[0].owner_module_id, "@mesh/i18n-miss");
    assert_eq!(misses[0].key.as_deref(), Some("nav.missing"));
    assert_eq!(misses[0].text, "!!nav.missing");
    assert_eq!(misses[0].snapshot_revision, 0);
    assert!(misses[0].missing);
}

#[test]
fn require_component_definition_specifier_returns_placeholder() {
    let caps = CapabilitySet::default();
    let mut ctx = ScriptContext::new("@mesh/component-host", caps).unwrap();
    ctx.load_script(
        r#"
local LocalChild = require("./child.mesh")
local ModuleChild = require("@mesh/audio-popover")
local_ok = LocalChild.__mesh_component_definition == true
module_source = ModuleChild.source
"#,
    )
    .unwrap();

    assert_eq!(ctx.state.get("local_ok"), Some(serde_json::json!(true)));
    assert_eq!(
        ctx.state.get("module_source"),
        Some(serde_json::json!("@mesh/audio-popover"))
    );
}

#[test]
fn import_named_returns_selected_field() {
    let caps = CapabilitySet::from_ids(["locale.read"]);
    let mut ctx = ScriptContext::new("@mesh/import-test", caps).unwrap();
    ctx.set_i18n_translations(HashMap::from([(
        "nav.volume".to_string(),
        "Volume".to_string(),
    )]));
    ctx.load_script(
        r#"
function init()
    local t = import("mesh.i18n", "t")
    label = t("nav.volume")
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();

    assert_eq!(ctx.state.get("label"), Some(serde_json::json!("Volume")));
}

#[test]
fn import_multiple_named_returns_in_order() {
    let caps = CapabilitySet::from_ids(["locale.read", "locale.write"]);
    let mut ctx = ScriptContext::new("@mesh/import-multi", caps).unwrap();
    ctx.load_script(
        r#"
function init()
    local current, set = import("mesh.locale", "current", "set")
    current_locale = current()
    set_type = type(set)
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();

    assert_eq!(
        ctx.state.get("current_locale"),
        Some(serde_json::json!("en"))
    );
    assert_eq!(
        ctx.state.get("set_type"),
        Some(serde_json::json!("function"))
    );
}

#[test]
fn import_with_no_names_is_equivalent_to_require() {
    let caps = CapabilitySet::from_ids(["locale.read"]);
    let mut ctx = ScriptContext::new("@mesh/import-default", caps).unwrap();
    ctx.set_i18n_translations(HashMap::from([(
        "nav.audio".to_string(),
        "Audio".to_string(),
    )]));
    ctx.load_script(
        r#"
function init()
    local i18n = import("mesh.i18n")
    label = i18n.t("nav.audio")
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();

    assert_eq!(ctx.state.get("label"), Some(serde_json::json!("Audio")));
}

#[test]
fn import_renames_freely() {
    let caps = CapabilitySet::from_ids(["locale.read"]);
    let mut ctx = ScriptContext::new("@mesh/import-rename", caps).unwrap();
    ctx.set_i18n_translations(HashMap::from([(
        "nav.battery".to_string(),
        "Battery".to_string(),
    )]));
    ctx.load_script(
        r#"
function init()
    local translate = import("mesh.i18n", "t")
    label = translate("nav.battery")
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();

    assert_eq!(ctx.state.get("label"), Some(serde_json::json!("Battery")));
}

#[test]
fn mesh_i18n_updates_existing_function_after_catalog_refresh() {
    let caps = CapabilitySet::from_ids(["locale.read"]);
    let mut ctx = ScriptContext::new("@mesh/i18n-refresh", caps).unwrap();
    ctx.set_i18n_translations(HashMap::from([(
        "nav.volume".to_string(),
        "Volume".to_string(),
    )]));
    ctx.load_script(
        r#"
function init()
    t = import("mesh.i18n", "t")
    label = t("nav.volume")
end
function refresh()
    label = t("nav.volume")
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();
    ctx.set_i18n_translations(HashMap::from([(
        "nav.volume".to_string(),
        "Hlasitosť".to_string(),
    )]));
    ctx.call_handler("refresh", &[]).unwrap();

    assert_eq!(ctx.state.get("label"), Some(serde_json::json!("Hlasitosť")));
}

#[test]
fn import_interface_command_member_is_callable() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/import-iface", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
function init()
    local VolumeChanged = import("mesh.audio@>=1.0", "VolumeChanged")
    seen_level = 0
    VolumeChanged:on(function(event) seen_level = event.level end)
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    ctx.emit_interface_event(
        "audio",
        "VolumeChanged",
        &serde_json::json!({ "level": 71 }),
    )
    .unwrap();

    assert_eq!(ctx.state.get("seen_level"), Some(serde_json::json!(71)));
}

#[test]
fn import_component_definition_member() {
    let caps = CapabilitySet::default();
    let mut ctx = ScriptContext::new("@mesh/import-component", caps).unwrap();
    ctx.load_script(
        r#"
local source = import("./child.mesh", "source")
child_source = source
"#,
    )
    .unwrap();

    assert_eq!(
        ctx.state.get("child_source"),
        Some(serde_json::json!("./child.mesh"))
    );
}

#[test]
fn import_requires_string_specifier() {
    let caps = CapabilitySet::default();
    let mut ctx = ScriptContext::new("@mesh/import-bad-spec", caps).unwrap();
    ctx.load_script(
        r#"
function init()
    ok = pcall(import, 42)
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();

    assert_eq!(ctx.state.get("ok"), Some(serde_json::json!(false)));
}

#[test]
fn pcall_unsupported_require_is_false_without_diagnostic() {
    let caps = CapabilitySet::default();
    let mut ctx = ScriptContext::new("@mesh/unsupported-test", caps).unwrap();
    ctx.load_script(
        r#"
function init()
    ok = pcall(require, "not-a-real-module")
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();

    assert_eq!(ctx.state.get("ok"), Some(serde_json::json!(false)));
    assert!(ctx.drain_diagnostics().is_empty());
}

#[test]
fn rejects_missing_interface_contract() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.load_script(
        r#"
function init()
    local audio = require("mesh.audio@>=1.0")
end
"#,
    )
    .unwrap();

    let err = ctx.call_init().unwrap_err();
    assert!(matches!(err, ScriptError::InterfaceUnavailable(_)));
}

#[test]
fn require_missing_interface_emits_visible_diagnostic() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/diagnostic-test", caps).unwrap();
    ctx.load_script(
        r#"
function init()
    require("mesh.audio@>=1.0")
end
"#,
    )
    .unwrap();

    let err = ctx.call_init().unwrap_err();
    assert!(matches!(err, ScriptError::InterfaceUnavailable(_)));
    let diagnostics = ctx.drain_diagnostics();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].module_id, "@mesh/diagnostic-test");
    assert_eq!(diagnostics[0].interface, "mesh.audio");
    assert_eq!(diagnostics[0].requested_version.as_deref(), Some(">=1.0"));
    assert!(diagnostics[0].reason.contains("missing contract"));
}

#[test]
fn pcall_require_still_emits_interface_diagnostic() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/pcall-test", caps).unwrap();
    ctx.load_script(
        r#"
ok = true

function init()
    ok = pcall(require, "mesh.audio")
end
"#,
    )
    .unwrap();

    ctx.call_init().unwrap();
    assert_eq!(ctx.state.get("ok"), Some(Value::Bool(false)));
    let diagnostics = ctx.drain_diagnostics();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].module_id, "@mesh/pcall-test");
    assert_eq!(diagnostics[0].interface, "mesh.audio");
}

#[test]
fn provider_only_require_is_unavailable_without_a_contract() {
    let caps = CapabilitySet::from_ids(["theme.read"]);
    let mut ctx = ScriptContext::new("@test/theme-widget", caps).unwrap();
    ctx.set_interface_catalog(theme_provider_only_catalog());
    ctx.load_script(
        r#"
function sync_theme_state()
    ok = pcall(require, "mesh.theme")
end
"#,
    )
    .unwrap();

    ctx.call_handler("sync_theme_state", &[]).unwrap();
    assert_eq!(
        ctx.state.get("ok"),
        Some(Value::Bool(false)),
        "every runnable service is typed: a provider with no contract is never bound"
    );
}

#[test]
fn rejects_legacy_mesh_require_syntax() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
function init()
    require("@mesh/audio@>=1.0")
end
"#,
    )
    .unwrap();

    let err = ctx.call_init().unwrap_err();
    assert!(
        matches!(err, ScriptError::LuaError(message) if message.contains("unsupported require: @mesh/audio@>=1.0"))
    );
}

fn contract_only_bluetooth_catalog() -> mesh_core_service::InterfaceCatalog {
    let mut catalog = mesh_core_service::InterfaceCatalog::default();
    catalog.register_contract(
        mesh_core_service::parse_interface_contract(
            "mesh.bluetooth",
            "1.0",
            &serde_json::json!({
                "state": {
                    "available": "boolean",
                    "powered": { "type": "boolean", "default": false },
                    "adapter": "string?"
                }
            }),
        )
        .unwrap(),
    );
    catalog
}

#[test]
fn absent_optional_service_reads_as_unavailable_with_contract_defaults() {
    let caps = CapabilitySet::from_ids(["service.bluetooth.read"]);
    let mut ctx = ScriptContext::new("@mesh/settings", caps).unwrap();
    ctx.set_interface_catalog(contract_only_bluetooth_catalog());
    ctx.set_optional_interfaces(["mesh.bluetooth".to_string()].into_iter().collect());
    ctx.load_script(
        r#"
available = nil
powered = nil
adapter_is_nil = nil

function init()
    local bluetooth = require("mesh.bluetooth@>=1.0")
    available = bluetooth.available
    powered = bluetooth.state.powered
    adapter_is_nil = bluetooth.adapter == nil
end
"#,
    )
    .unwrap();
    ctx.call_init().unwrap();

    assert_eq!(ctx.state.get("available"), Some(Value::Bool(false)));
    assert_eq!(ctx.state.get("powered"), Some(Value::Bool(false)));
    assert_eq!(ctx.state.get("adapter_is_nil"), Some(Value::Bool(true)));
    assert!(ctx.drain_diagnostics().is_empty());
}

#[test]
fn a_partial_payload_reads_contract_defaults_for_the_fields_it_lacks() {
    let mut catalog = contract_only_bluetooth_catalog();
    catalog.register_provider(mesh_core_service::InterfaceProvider {
        interface: "mesh.bluetooth".into(),
        version: Some("1.0".into()),
        base_module: None,
        provider_module: "@mesh/bluez".into(),
        backend_name: "bluez".into(),
        priority: 100,
    });
    let caps = CapabilitySet::from_ids(["service.bluetooth.read"]);
    let mut ctx = ScriptContext::new("@mesh/settings", caps).unwrap();
    ctx.set_interface_catalog(catalog);
    ctx.load_script(
        r#"
local bluetooth = require("mesh.bluetooth")
function read()
    available = bluetooth.available
    powered = bluetooth.powered
    nested_powered = bluetooth.state.powered
    adapter_is_nil = bluetooth.adapter == nil
    snapshot = bluetooth.__mesh_snapshot()
end
"#,
    )
    .unwrap();
    // The shell's lifecycle transition publishes `available` alone before the
    // provider's first snapshot.
    ctx.apply_service_payload("bluetooth", &serde_json::json!({ "available": true }));
    ctx.call_handler("read", &[]).unwrap();

    assert_eq!(ctx.state.get("available"), Some(Value::Bool(true)));
    assert_eq!(ctx.state.get("powered"), Some(Value::Bool(false)));
    assert_eq!(ctx.state.get("nested_powered"), Some(Value::Bool(false)));
    assert_eq!(ctx.state.get("adapter_is_nil"), Some(Value::Bool(true)));
    let snapshot: Value =
        serde_json::from_str(ctx.state.get("snapshot").unwrap().as_str().unwrap()).unwrap();
    assert_eq!(
        snapshot["state"],
        serde_json::json!({ "available": true, "powered": false })
    );
}

#[test]
fn absent_optional_import_binds_an_unavailable_proxy() {
    let caps = CapabilitySet::from_ids(["service.bluetooth.read"]);
    let mut ctx = ScriptContext::new("@mesh/settings", caps).unwrap();
    ctx.set_interface_catalog(contract_only_bluetooth_catalog());
    ctx.set_optional_interfaces(["mesh.bluetooth".to_string()].into_iter().collect());
    ctx.load_script_with_interface_imports(
        r#"
available = nil

function init()
    available = bluetooth.available
end
"#,
        &[ScriptInterfaceImport {
            alias: "bluetooth".into(),
            interface: "mesh.bluetooth".into(),
            version: Some(">=1.0".into()),
        }],
    )
    .unwrap();
    ctx.call_init().unwrap();

    assert_eq!(ctx.state.get("available"), Some(Value::Bool(false)));
    assert!(!ctx.interface_bindings.contains_key("bluetooth"));
}

#[test]
fn required_service_with_no_provider_installed_requires_to_an_unavailable_proxy() {
    let caps = CapabilitySet::from_ids(["service.bluetooth.read"]);
    let mut ctx = ScriptContext::new("@mesh/settings", caps).unwrap();
    ctx.set_interface_catalog(contract_only_bluetooth_catalog());
    ctx.load_script_with_interface_imports(
        r#"
available = nil
required_available = nil

function init()
    available = bluetooth.available
    required_available = require("mesh.bluetooth@>=1.0").available
end
"#,
        &[ScriptInterfaceImport {
            alias: "bluetooth".into(),
            interface: "mesh.bluetooth".into(),
            version: Some(">=1.0".into()),
        }],
    )
    .unwrap();
    ctx.call_init().unwrap();

    assert_eq!(ctx.state.get("available"), Some(Value::Bool(false)));
    assert_eq!(
        ctx.state.get("required_available"),
        Some(Value::Bool(false))
    );
    assert!(!ctx.interface_bindings.contains_key("bluetooth"));
}

#[test]
fn a_published_snapshot_replaces_the_absent_state() {
    let caps = CapabilitySet::from_ids(["service.audio.read"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(audio_catalog());
    ctx.load_script(
        r#"
local audio = require("mesh.audio")
before = nil
after = nil

function read_before()
    before = audio.available
end

function read_after()
    after = audio.available
end
"#,
    )
    .unwrap();
    ctx.call_handler("read_before", &[]).unwrap();
    ctx.apply_service_payload("audio", &serde_json::json!({ "percent": 10 }));
    ctx.call_handler("read_after", &[]).unwrap();

    assert_eq!(ctx.state.get("before"), Some(Value::Bool(false)));
    assert_eq!(ctx.state.get("after"), Some(Value::Bool(true)));
}

#[test]
fn json_decoding_is_available_without_host_grants() {
    let mut context = ScriptContext::new("@test/json", CapabilitySet::default()).unwrap();
    context
        .load_script(
            r#"
local decoded = mesh.json.decode('{"label":"workspace","value":null}')
label = decoded.label
is_null = decoded.value == mesh.json.null
"#,
        )
        .unwrap();
    assert_eq!(
        context.state.get("label"),
        Some(serde_json::json!("workspace"))
    );
    assert_eq!(context.state.get("is_null"), Some(serde_json::json!(true)));
}

#[test]
fn luau_libraries_load_once_in_a_private_environment() {
    let root = std::env::temp_dir().join(format!("mesh-luau-library-{}", std::process::id()));
    std::fs::create_dir_all(root.join("nested")).unwrap();
    std::fs::write(
        root.join("volume.luau"),
        "loads = (loads or 0) + 1\nlocal M = {}\nfunction M.icon(level) return level > 50 and 'high' or 'low' end\nreturn M",
    )
    .unwrap();
    std::fs::write(root.join("nested/value.luau"), "return 7").unwrap();
    let mut libraries = LuauLibraries::default();
    libraries.insert("@alice/kit", &root);
    let mut ctx = ScriptContext::new("@alice/widget", CapabilitySet::default()).unwrap();
    ctx.set_luau_libraries(libraries);
    ctx.load_script(
        r#"
local volume = require("@alice/kit/volume")
same = volume == require("@alice/kit/volume")
icon = volume.icon(80)
nested = require("@alice/kit/nested/value")
leaked = loads == nil
undeclared = pcall(require, "@bob/kit/volume")
escaped = pcall(require, "@alice/kit/../volume")
"#,
    )
    .unwrap();

    assert_eq!(ctx.state.get("same"), Some(Value::Bool(true)));
    assert_eq!(ctx.state.get("icon"), Some(Value::String("high".into())));
    assert_eq!(ctx.state.get("nested"), Some(Value::from(7)));
    assert_eq!(ctx.state.get("leaked"), Some(Value::Bool(true)));
    assert_eq!(ctx.state.get("undeclared"), Some(Value::Bool(false)));
    assert_eq!(ctx.state.get("escaped"), Some(Value::Bool(false)));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn named_component_export_resolves_before_a_library_file_of_the_same_name() {
    let root =
        std::env::temp_dir().join(format!("mesh-luau-component-export-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("mixer.luau"), "return { library = true }").unwrap();
    std::fs::write(root.join("model.luau"), "return { library = true }").unwrap();
    let mut libraries = LuauLibraries::default();
    libraries.insert("@alice/audio", &root);
    libraries.insert_component("@alice/audio/mixer");
    libraries.insert_component("@bob/kit/view");
    let mut ctx = ScriptContext::new("@alice/widget", CapabilitySet::default()).unwrap();
    ctx.set_luau_libraries(libraries);
    ctx.load_script(
        r#"
local Mixer = require("@alice/audio/mixer")
mixer_is_component = Mixer.__mesh_component_definition == true and Mixer.library == nil
mixer_source = Mixer.source
model_is_library = require("@alice/audio/model").library == true
view_is_component = require("@bob/kit/view").__mesh_component_definition == true
"#,
    )
    .unwrap();

    assert_eq!(ctx.state.get("mixer_is_component"), Some(Value::Bool(true)));
    assert_eq!(
        ctx.state.get("mixer_source"),
        Some(Value::String("@alice/audio/mixer".into()))
    );
    assert_eq!(ctx.state.get("model_is_library"), Some(Value::Bool(true)));
    assert_eq!(ctx.state.get("view_is_component"), Some(Value::Bool(true)));
    std::fs::remove_dir_all(root).unwrap();
}

fn thermal_catalog(features: &[&str]) -> mesh_core_service::InterfaceCatalog {
    thermal_catalog_with_provider(features, true)
}

fn thermal_catalog_with_provider(
    features: &[&str],
    provider: bool,
) -> mesh_core_service::InterfaceCatalog {
    let mut catalog = mesh_core_service::InterfaceCatalog::default();
    catalog.register_contract(
        mesh_core_service::parse_interface_contract(
            "mesh.thermal",
            "1.0",
            &serde_json::json!({
                "state": {
                    "available": { "type": "boolean" },
                    "fans": { "type": "int?", "default": 4 },
                    "temperature": { "type": "int?", "default": 20 }
                },
                "methods": { "calibrate": "()", "set_fan": "()" },
                "features": { "fan-control": { "members": ["fans", "set_fan"] } },
                "capabilities": {
                    "read": ["service.thermal.read"],
                    "methods": {
                        "calibrate": ["service.thermal.control"],
                        "set_fan": ["service.thermal.control"]
                    }
                }
            }),
        )
        .unwrap(),
    );
    if provider {
        catalog.register_provider(mesh_core_service::InterfaceProvider {
            interface: "mesh.thermal".into(),
            version: Some("1.0".into()),
            base_module: None,
            provider_module: "@alice/thermal".into(),
            backend_name: "thermal".into(),
            priority: 100,
        });
        catalog.register_provider_features("mesh.thermal", "@alice/thermal", features.iter().copied());
    }
    catalog
}

fn thermal_context(features: &[&str]) -> ScriptContext {
    let caps = CapabilitySet::from_ids(["service.thermal.read", "service.thermal.control"]);
    let mut ctx = ScriptContext::new("@alice/panel", caps).unwrap();
    ctx.set_interface_catalog(thermal_catalog(features));
    ctx.load_script(
        r#"
local thermal = require("mesh.thermal")
supported = thermal:supports("fan-control")
dot_supported = thermal.supports("fan-control")
unknown = thermal:supports("turbo")
local result = thermal.set_fan()
fan_call_ok = result.ok ~= false
fan_call_error = result.error
fans_seen = nil
nested_fans_seen = nil
initial_direct = thermal.fans
initial_nested = thermal.state.fans
function read_fans()
    fans_seen = thermal.fans
    nested_fans_seen = thermal.state.fans
end
"#,
    )
    .unwrap();
    ctx.apply_service_payload(
        "thermal",
        &serde_json::json!({ "available": true, "fans": 2 }),
    );
    ctx.call_handler("read_fans", &[]).unwrap();
    ctx
}

#[test]
fn service_snapshots_gate_defaults_and_replacement_payloads() {
    for enabled in [false, true] {
        let caps = CapabilitySet::from_ids(["service.thermal.read", "service.thermal.control"]);
        let mut ctx = ScriptContext::new("@alice/panel", caps).unwrap();
        let features = if enabled { &["fan-control"][..] } else { &[] };
        ctx.set_interface_catalog(thermal_catalog(features));
        ctx.load_script(
            r#"
local thermal = require("mesh.thermal")
function snapshot()
    document = thermal.__mesh_snapshot()
end
"#,
        )
        .unwrap();
        for fans in [4, 2] {
            if fans == 2 {
                ctx.apply_service_payload(
                    "thermal",
                    &serde_json::json!({"fans": fans, "temperature": 21}),
                );
            }
            ctx.call_handler("snapshot", &[]).unwrap();
            let document = ctx.state.get("document").unwrap();
            let parsed: Value = serde_json::from_str(document.as_str().unwrap()).unwrap();
            let state = &parsed["state"];
            assert_eq!(state.get("fans"), enabled.then_some(Value::from(fans)).as_ref());
            assert!(state.get("temperature").is_some());
        }
    }
}

#[test]
fn unsupported_contract_features_are_absent_from_the_proxy() {
    let mut ctx = thermal_context(&[]);
    assert_eq!(ctx.state.get("supported"), Some(Value::Bool(false)));
    assert_eq!(ctx.state.get("dot_supported"), Some(Value::Bool(false)));
    assert_eq!(ctx.state.get("unknown"), Some(Value::Bool(false)));
    assert_eq!(ctx.state.get("fan_call_ok"), Some(Value::Bool(false)));
    assert_eq!(
        ctx.state.get("fan_call_error"),
        Some(Value::String(
            "mesh.thermal provider does not support feature 'fan-control'".into()
        ))
    );
    assert_eq!(ctx.state.get("fans_seen"), None);
    assert_eq!(ctx.state.get("nested_fans_seen"), None);
    assert_eq!(ctx.state.get("initial_direct"), None);
    assert_eq!(ctx.state.get("initial_nested"), None);
    assert!(
        ctx.drain_published_events().is_empty(),
        "a gated call is never dispatched"
    );
}

#[test]
fn advertised_contract_features_dispatch_normally() {
    let mut ctx = thermal_context(&["fan-control"]);
    assert_eq!(ctx.state.get("supported"), Some(Value::Bool(true)));
    assert_eq!(ctx.state.get("unknown"), Some(Value::Bool(false)));
    assert_eq!(ctx.state.get("fan_call_ok"), Some(Value::Bool(true)));
    assert_eq!(ctx.state.get("fans_seen"), Some(Value::from(2)));
    assert_eq!(ctx.state.get("nested_fans_seen"), Some(Value::from(2)));
    assert_eq!(ctx.state.get("initial_direct"), Some(Value::from(4)));
    assert_eq!(ctx.state.get("initial_nested"), Some(Value::from(4)));
    assert!(
        ctx.drain_published_events()
            .iter()
            .any(|event| event.channel == "mesh.thermal.set_fan")
    );
}

#[test]
fn missing_provider_hides_feature_defaults_in_both_state_paths() {
    let caps = CapabilitySet::from_ids(["service.thermal.read"]);
    let mut ctx = ScriptContext::new("@alice/panel", caps).unwrap();
    ctx.set_interface_catalog(thermal_catalog_with_provider(&[], false));
    ctx.load_script(
        r#"
local thermal = require("mesh.thermal")
direct_hidden = thermal.fans == nil
nested_hidden = thermal.state.fans == nil
direct_default = thermal.temperature
nested_default = thermal.state.temperature
"#,
    )
    .unwrap();
    assert_eq!(ctx.state.get("direct_hidden"), Some(Value::Bool(true)));
    assert_eq!(ctx.state.get("nested_hidden"), Some(Value::Bool(true)));
    assert_eq!(ctx.state.get("direct_default"), Some(Value::from(20)));
    assert_eq!(ctx.state.get("nested_default"), Some(Value::from(20)));
}

#[test]
fn locale_first_day_guards_named_imports_and_only_queues_valid_writes() {
    use mesh_core_frontend_abi::FrontendEffect;
    for (capability, read, write) in [("locale.read", true, false), ("locale.write", false, true)] {
        let mut ctx =
            ScriptContext::new("@mesh/calendar-test", CapabilitySet::from_ids([capability]))
                .unwrap();
        ctx.load_script(
            r#"
function init()
    read_ok = pcall(import, "mesh.locale", "first_day")
    write_ok = pcall(import, "mesh.locale", "set_first_day")
    if mesh.locale.first_day then
        local day = mesh.locale.first_day()
        assert(day == "monday" or day == "sunday" or day == "saturday")
    end
    if mesh.locale.set_first_day then
        assert(not pcall(mesh.locale.set_first_day, "funday"))
        mesh.locale.set_first_day("sunday")
        mesh.locale.set_first_day(nil)
    end
end
"#,
        )
        .unwrap();
        ctx.call_init().unwrap();
        assert_eq!(ctx.state.get("read_ok"), Some(serde_json::json!(read)));
        assert_eq!(ctx.state.get("write_ok"), Some(serde_json::json!(write)));
        let effects = ctx.drain_shell_effects();
        if write {
            assert!(matches!(
                effects.as_slice(),
                [
                    FrontendEffect::SetFirstDay { first_day: Some(day) },
                    FrontendEffect::SetFirstDay { first_day: None }
                ] if day == "sunday"
            ));
        } else {
            assert!(effects.is_empty());
        }
    }
}

#[test]
fn locale_hour_cycle_reports_the_effective_cycle() {
    let caps = CapabilitySet::from_ids(["locale.read"]);
    let mut ctx = ScriptContext::new("@mesh/locale-test", caps).unwrap();
    ctx.load_script(
        r#"
cycle = ""
function read_cycle()
    cycle = mesh.locale.hour_cycle()
end
"#,
    )
    .unwrap();
    ctx.call_handler("read_cycle", &[]).unwrap();
    let cycle = ctx.state.get("cycle").unwrap();
    assert!(cycle == serde_json::json!("h12") || cycle == serde_json::json!("h23"), "{cycle}");
}

#[test]
fn a_component_script_translates_with_the_global_t() {
    let component = mesh_core_component::parser::parse_component(
        r#"<template><text>{label}</text></template>
<script lang="luau">
label = ""
function init() label = t("nav.apps", { count = 3 }) end
function shadowed() local t = function(key) return key end label = t("own") end
</script>"#,
    )
    .unwrap();
    let mut ctx = ScriptContext::new(
        "@mesh/global-t",
        CapabilitySet::from_ids(["locale.read"]),
    )
    .unwrap();
    ctx.set_i18n_translations(HashMap::from([(
        "nav.apps".to_string(),
        "Apps: {count}".to_string(),
    )]));
    ctx.load_script(&component.script.as_ref().unwrap().source)
        .unwrap();
    ctx.call_init().unwrap();
    assert_eq!(ctx.state.get("label"), Some(serde_json::json!("Apps: 3")));
    ctx.call_handler("shadowed", &[]).unwrap();
    assert_eq!(ctx.state.get("label"), Some(serde_json::json!("own")));
}

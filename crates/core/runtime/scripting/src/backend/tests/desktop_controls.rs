use super::*;
use serde_json::json;

#[test]
fn notification_preferences_refresh_without_restarting_or_replaying_messages() {
    let (settings, updates) = tokio::sync::watch::channel(json!({}));
    let mut ctx = BackendScriptContext::new_with_live_settings_and_capabilities(
        "@mesh/freedesktop-notifications",
        updates,
        mesh_core_capability::CapabilitySet::default(),
    );
    let mut script = bundled_backend_script(
        "../../../../modules/backend/freedesktop-notifications/src/main.luau",
    );
    script.push_str(
        r#"
        function on_command_deliver(self)
            local _, event = notify({"Mail", 0, "", "Subject", "Body", {}, {}, 60000})
            return {ok = event ~= nil, lock = state.lock_screen_content}
        end
        "#,
    );
    ctx.load_script(&script).unwrap();
    let lua = ctx.ensure_lua().unwrap().clone();
    lua.load(
        r#"
        served = 0
        mesh.dbus_serve = function() served += 1; return {id = 4} end
        "#,
    )
    .exec()
    .unwrap();
    let defaults = ctx.call_init().unwrap().unwrap();
    assert_eq!(defaults["banner_content"], "show");
    assert_eq!(defaults["lock_screen_content"], "count");
    assert_eq!(defaults["group_by_app"], false);
    assert_eq!(ctx.poll_interval_ms(), 0);
    assert_eq!(command(&mut ctx, "deliver", json!({}))["ok"], true);
    assert_eq!(ctx.poll_interval_ms(), 500);
    settings
        .send(json!({"group_by_app":true,"banner_content":"app","lock_screen_content":"hide"}))
        .unwrap();
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["group_by_app"], true);
    assert_eq!(state["banner_content"], "app");
    assert_eq!(state["lock_screen_content"], "hide");
    assert_eq!(state["notifications"][0]["summary"], "Subject");
    assert_eq!(state["notifications"][0]["popup"], true);
    command(&mut ctx, "hide_popup", json!({"id":1}));
    assert_eq!(ctx.poll_interval_ms(), 0);
    assert!(ctx.drain_events().is_empty());
    settings
        .send(json!({"banner_content":"invalid","lock_screen_content":true}))
        .unwrap();
    let state = ctx.run_poll().unwrap().unwrap();
    assert_eq!(state["banner_content"], "hide");
    assert_eq!(state["lock_screen_content"], "hide");
    assert_eq!(state["notifications"][0]["popup"], false);
    settings
        .send(json!({"banner_content":"hide","lock_screen_content":"show"}))
        .unwrap();
    assert_eq!(command(&mut ctx, "deliver", json!({}))["lock"], "show");
    assert_eq!(lua.globals().get::<u32>("served").unwrap(), 1);
    command(&mut ctx, "snooze", json!({"minutes":1}));
    command(&mut ctx, "hide_popup", json!({"id":2}));
    assert!((1_000..=60_000).contains(&ctx.poll_interval_ms()));
    command(&mut ctx, "set_dnd", json!({"enabled":false}));
    assert_eq!(ctx.poll_interval_ms(), 0);
}

const KEYBOARD_HOST: &str = r#"
    options = {
        kb_layout = "us,sk", kb_variant = ",qwerty", kb_file = "[[EMPTY]]",
        kb_options = "compose:ralt,grp:alt_shift_toggle,grp_led:caps",
    }
    active, calls, switches, catalogs = 1, {}, {}, 0
    mesh.socket_stream = function() return { id = 1 } end
    mesh.socket_request = function(_, command)
        if command == "j/devices" then
            return { success = true, response = string.format([[
                {"keyboards":[{"main":false,"name":"other","layout":"de"},
                    {"main":true,"name":"main","layout":"%s","variant":"%s","options":"%s",
                    "active_keymap":"%s","active_layout_index":%d}]}
            ]], override or options.kb_layout, options.kb_variant, options.kb_options,
                active == 0 and "English (US)" or "Slovak (QWERTY)", active) }
        end
        local index = command:match("^switchxkblayout all (%d+)$")
        if index then
            table.insert(switches, tonumber(index))
            if not reject_switch then active = tonumber(index) end
            return { success = true, response = "ok" }
        end
        local key = command:match("^j/getoption input:(.+)")
        local value = options[key]
        local entry = value and string.format('{"str":"%s"}', value == "" and "[[EMPTY]]" or value)
            or '{"float":0}'
        return { success = true, response = entry }
    end
    mesh.read_file = function(path)
        catalogs += 1
        assert(path:match("/X11/xkb/rules/evdev%.lst$"))
        if missing or path:sub(1, 4) == "/usr" then return { success = false } end
        return { success = true, contents = [[
! layout
  us    English (US)
  sk    Slovak
  de    German
! variant
  qwerty    sk: Slovak (QWERTY)
  alt-intl  us: English (US, alt. intl.)
! option
  grp   Switching
]] }
    end
    mesh.exec = function(program, args)
        if program == "sh" then return { success = true, stdout = "session" } end
        assert(program == "hyprctl" and args[1] == "eval")
        table.insert(calls, args[2])
        for key, value in args[2]:gmatch('(kb_%w+) = "([^"]*)"') do
            options[key] = value
        end
        if discard_once then
            discard_once = false
            options.kb_layout, options.kb_variant = "us", ""
        end
        active = 0
        return { success = true, stdout = "ok" }
    end
"#;

fn keyboard_context(root: &std::path::Path) -> BackendScriptContext {
    let mut ctx = BackendScriptContext::new_with_storage_root("@mesh/hyprland-input", root);
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/hyprland-input/src/main.luau",
    ))
    .unwrap();
    ctx.ensure_lua()
        .unwrap()
        .load(KEYBOARD_HOST)
        .exec()
        .unwrap();
    ctx
}

fn command(
    ctx: &mut BackendScriptContext,
    name: &str,
    payload: serde_json::Value,
) -> serde_json::Value {
    let outcome = ctx.run_command_finished(name, &payload).unwrap();
    assert!(outcome.error.is_none(), "{name}: {:?}", outcome.error);
    outcome.result
}

#[test]
fn keyboard_layouts_preserve_variant_slots_selection_and_non_group_options() {
    let root = temp_storage_root("keyboard-layouts");
    let mut ctx = keyboard_context(&root);
    let initial = ctx.call_init().unwrap().unwrap();
    assert_eq!(initial["keyboard_sources"][1]["variant"], "qwerty");
    assert_eq!(initial["keyboard_toggle"], "grp:alt_shift_toggle");
    let lua = ctx.ensure_lua().unwrap().clone();
    assert_eq!(lua.globals().get::<u32>("catalogs").unwrap(), 0);
    let catalog = command(&mut ctx, "keyboard_layout_catalog", json!({}));
    assert_eq!(catalog["issue"], "");
    assert_eq!(catalog["layouts"].as_array().unwrap().len(), 5);
    assert_eq!(catalog["layouts"][3]["name"], "Slovak (QWERTY)");
    let edited = command(
        &mut ctx,
        "set_keyboard_layouts",
        json!({ "layouts": [
            {"layout":"de","variant":""},
            {"layout":"us","variant":""},
            {"layout":"sk","variant":"qwerty"}
        ] }),
    );
    assert_eq!(edited["ok"], true, "{edited}");
    lua.load(
        r#"
            assert(active == 2 and #calls == 1 and #switches == 1)
            assert(options.kb_layout == "de,us,sk" and options.kb_variant == ",,qwerty")
            assert(not calls[1]:find("kb_options"))
        "#,
    )
    .exec()
    .unwrap();
    let switched = command(&mut ctx, "select_keyboard_layout", json!({ "index": 1 }));
    assert_eq!(switched["ok"], true);
    let changed = command(
        &mut ctx,
        "set_keyboard_toggle",
        json!({ "toggle": "grp:win_space_toggle" }),
    );
    assert_eq!(changed["ok"], true);
    lua.load(
        r#"
            assert(active == 1 and #calls == 2)
            assert(options.kb_options == "compose:ralt,grp_led:caps,grp:win_space_toggle")
            assert(not calls[2]:find("kb_layout"))
        "#,
    )
    .exec()
    .unwrap();
    ctx.flush_storage();
    drop(ctx);
    let mut ctx = keyboard_context(&root);
    ctx.set_has_consumers(false);
    ctx.call_init().unwrap();
    let lua = ctx.ensure_lua().unwrap().clone();
    lua.load(
        r#"
            assert(options.kb_layout == "de,us,sk" and options.kb_variant == ",,qwerty")
            assert(options.kb_options == "compose:ralt,grp_led:caps,grp:win_space_toggle")
        "#,
    )
    .exec()
    .unwrap();
    ctx.set_has_consumers(true);
    ctx.run_demand_hook(true).unwrap();
    assert_eq!(ctx.run_poll().unwrap().unwrap()["keyboard_managed"], true);
    let reset = command(&mut ctx, "reset_keyboard_layouts", json!({}));
    assert_eq!(reset["ok"], true, "{reset}");
    lua.load(
        r#"
            assert(options.kb_layout == "us,sk" and options.kb_variant == ",qwerty")
            assert(options.kb_options == "compose:ralt,grp_led:caps,grp:alt_shift_toggle")
            assert(not state.keyboard_managed)
        "#,
    )
    .exec()
    .unwrap();
    drop(ctx);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn keyboard_layouts_refuse_invalid_values_and_roll_back_compositor_fallbacks() {
    let root = temp_storage_root("invalid-keyboard-layouts");
    let mut ctx = keyboard_context(&root);
    ctx.call_init().unwrap();
    let lua = ctx.ensure_lua().unwrap().clone();
    let us = json!({"layout":"us","variant":""});
    for layouts in [
        json!([]),
        json!([us, us]),
        json!([us, us, us, us, us]),
        json!([{ "layout": "de", "variant": "qwerty" }]),
        json!([{ "layout": "sk\", other = \"", "variant": "" }]),
    ] {
        let result = command(
            &mut ctx,
            "set_keyboard_layouts",
            json!({ "layouts": layouts }),
        );
        assert_eq!(result["error"], "invalid_layout");
    }
    let result = command(
        &mut ctx,
        "set_keyboard_toggle",
        json!({ "toggle": "grp:no_such_toggle" }),
    );
    assert_eq!(result["error"], "invalid_shortcut");
    assert_eq!(
        command(&mut ctx, "select_keyboard_layout", json!({ "index": 2 }))["ok"],
        false
    );
    for (setup, issue) in [
        ("missing = true", "catalog_unavailable"),
        (
            "missing = false; options.kb_file = 'custom'",
            "custom_keymap",
        ),
        ("options.kb_file = ''; override = 'de'", "device_override"),
    ] {
        lua.load(setup).exec().unwrap();
        let result = command(&mut ctx, "keyboard_layout_catalog", json!({}));
        assert_eq!(result["issue"], issue);
    }
    lua.load("assert(#calls == 0 and #switches == 0); override = nil; discard_once = true")
        .exec()
        .unwrap();
    let result = command(
        &mut ctx,
        "set_keyboard_layouts",
        json!({ "layouts": [{ "layout": "de", "variant": "" }] }),
    );
    assert_eq!(result["error"], "apply_failed", "{result}");
    lua.load(
        r#"
            assert(#calls == 2 and active == 1)
            assert(options.kb_layout == "us,sk" and options.kb_variant == ",qwerty")
            assert(not state.keyboard_managed)
        "#,
    )
    .exec()
    .unwrap();
    drop(ctx);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn atspi_changes_only_accessibility_support_and_confirms_each_write() {
    let mut ctx = BackendScriptContext::new("@mesh/atspi-accessibility");
    ctx.load_script(&bundled_backend_script(
        "../../../../modules/backend/atspi-accessibility/src/main.luau",
    ))
    .unwrap();
    let lua = ctx.ensure_lua().unwrap().clone();
    lua.load(
        r#"
        enabled, requested, reachable, writable, writes = false, false, true, true, 0
        mesh.dbus_subscribe = function(bus, request)
            assert(bus == "session" and request.sender == "org.a11y.Bus")
            assert(request.member == "PropertiesChanged" and request.path_namespace == "/org/a11y/bus")
            return { id = 100 }
        end
        mesh.dbus_call = function(bus, request)
            assert(bus == "session" and request.destination == "org.a11y.Bus")
            assert(request.interface == "org.freedesktop.DBus.Properties" and request.path == "/org/a11y/bus")
            assert(request.args[1] == "org.a11y.Status")
            if not reachable then return { success = false } end
            if request.member == "GetAll" then
                assert(request.signature == "s")
                return { success = true, body = { { signature = "a{sv}", value = {
                    IsEnabled = { signature = "b", value = enabled },
                    ScreenReaderEnabled = { signature = "b", value = requested },
                } } } }
            end
            assert(request.member == "Set" and request.signature == "ssv")
            assert(request.args[2] == "IsEnabled" and request.args[3].signature == "b")
            writes += 1
            if writable then enabled = request.args[3].value end
            return { success = true }
        end
        "#,
    )
    .exec()
    .unwrap();
    let initial = ctx.call_init().unwrap().unwrap();
    assert_eq!(initial["available"], true);
    assert_eq!(initial["enabled"], false);
    let mut set = |enabled| {
        ctx.run_command_finished("set_enabled", &json!({ "enabled": enabled }))
            .unwrap()
            .result
    };
    assert_eq!(set(true)["ok"], true);
    assert_eq!(set(true)["ok"], true);
    lua.globals().set("requested", true).unwrap();
    assert_eq!(set(false)["error"], "screen_reader_requested");
    lua.globals().set("reachable", false).unwrap();
    assert_eq!(set(false)["error"], "unavailable");
    assert_eq!(lua.globals().get::<u32>("writes").unwrap(), 1);
    lua.load("reachable, requested, writable = true, false, false")
        .exec()
        .unwrap();
    assert_eq!(set(false)["ok"], false, "unchanged readback is a failure");
    lua.globals().set("writable", true).unwrap();
    assert_eq!(set(false)["ok"], true);
    assert_eq!(lua.globals().get::<u32>("writes").unwrap(), 3);
}

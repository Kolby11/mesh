local test = require("mesh.test")
local outcome = require("@mesh/settings/outcome")
local search = require("@mesh/settings/search")

local SLOVAK = { shell = { i18n = { locale = "sk" } } }

local function open(h, tab, services, settings, width)
    local ui = h.mount({ services = services or {}, settings = settings, width = width or 1200, output = { width = (width or 1200) + 120, height = 900 } })
    h.advance(200)
    ui:find({ role = "tab", name = tab }):click()
    h.advance(300)
    return ui
end

local function labelled(ui, role, label)
    for _, el in ui:all({ role = role }) do
        if el.attrs["aria-label"] == label then return el end
    end
    return nil
end

local function selected_tab(ui)
    for _, el in ui:all({ role = "tab" }) do
        if el.selected then return el.name end
    end
    return nil
end

local function installed(count)
    local rows = {}
    for index = 1, count do
        rows[index] = { id = "app" .. index, name = "App " .. index, icon = "", pinned = false, running = false, focused = false, windows = 0 }
    end
    rows[count + 1] = { id = "zahrada", name = "Záhrada", icon = "", pinned = false, running = false, focused = false, windows = 0 }
    return { ["mesh.apps"] = { available = true, installed = rows } }
end

local function input_service()
    return { ["mesh.input"] = { available = true, pointer_speed = 0, left_handed = false, cursor_size = 24, natural_scroll = false, tap_to_click = false, disable_while_typing = false } }
end

test("search ignores case and accents and says when nothing matches", function(h)
    local ui = h.mount({ width = 1200, settings = SLOVAK, output = { width = 1320, height = 900 } })
    h.advance(200)
    local field = ui:find({ role = "text-input", name = "Hľadať v nastaveniach" })
    field:type("ZVYRAZNENIA")
    h.advance(200)
    h.expect(selected_tab(ui)).equals("Vzhľad")
    h.expect(ui:text()).lacks("Nenašli sa žiadne nastavenia")
    field:type("xyz")
    h.advance(200)
    h.expect(ui:text()).contains("Nenašli sa žiadne nastavenia")
    h.expect(ui:diagnostics()).count(0)
end)

test("search opens the diagnostics page", function(h)
    local ui = h.mount({ width = 1200, output = { width = 1320, height = 900 } })
    h.advance(200)
    ui:find({ role = "text-input", name = "Search settings" }):type("problems")
    h.advance(200)
    h.expect(selected_tab(ui)).equals("Diagnostics")
end)

test("a refused device change is reported and the notice can be dismissed", function(h)
    local ui = open(h, "Mouse & Touchpad", input_service())
    h.reply("mesh.input", "set_left_handed", { ok = false, error = "denied" })
    labelled(ui, "switch", "Left-handed mode"):click()
    h.advance(300)
    h.expect(ui:calls("mesh.input")[1].method).equals("set_left_handed")
    h.expect(ui:text()).contains("That change could not be saved")
    ui:find({ role = "button", name = "Dismiss" }):click()
    h.advance(100)
    h.expect(ui:text()).lacks("That change could not be saved")
end)

test("a slider whose write is refused goes back to the provider's value", function(h)
    local ui = open(h, "Mouse & Touchpad", input_service())
    h.reply("mesh.input", "set_pointer_speed", { ok = false, error = "denied" })
    labelled(ui, "slider", "Pointer speed"):drag_by(60, 0)
    h.advance(400)
    h.expect(ui:text()).contains("That change could not be saved")
    h.expect(tonumber(labelled(ui, "slider", "Pointer speed").value)).equals(0)
end)

test("a refused bluetooth action is reported", function(h)
    local ui = open(h, "Bluetooth", { ["mesh.bluetooth"] = {
        available = true, powered = true, scanning = false, adapter_name = "desk", adapter_address = "00", discoverable = false, pairable = true,
        paired_devices = {}, nearby_devices = { { id = "AA", address = "AA", name = "Speaker", kind = "", icon = "", paired = false, connected = false, trusted = false, blocked = false, battery = 0, rssi = 0, vendor_id = "", product_id = "" } },
    } })
    h.reply("mesh.bluetooth", "pair", { ok = false, error = "timeout" })
    labelled(ui, "button", "Pair Speaker"):click()
    h.advance(200)
    h.expect(ui:text()).contains("That did not work")
end)

test("every installed app can be reached by search or by showing more", function(h)
    local ui = open(h, "Apps", installed(20))
    h.expect(ui:text()).contains("App 12")
    h.expect(ui:text()).lacks("App 13")
    ui:find({ role = "button", name = "Show more" }):click()
    h.advance(200)
    h.expect(ui:text()).contains("App 20")
    h.expect(ui:query({ role = "button", name = "Show more" })).missing()
    local field = labelled(ui, "text-input", "Find an application")
    field:type("zahr")
    h.advance(200)
    h.expect(ui:text()).contains("Záhrada")
    h.expect(ui:text()).lacks("App 1")
    labelled(ui, "text-input", "Find an application"):type("qq")
    h.advance(200)
    h.expect(ui:text()).contains("No matches")
end)

test("the sound page mixes each playing application", function(h)
    local ui = open(h, "Sound", {
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.audio-devices"] = {
            available = true, sources = {},
            sinks = { { id = 40, name = "Speakers", default = true, volume = 40, muted = false }, { id = 41, name = "Headset", default = false, volume = 40, muted = false } },
            streams = { { id = 70, name = "Firefox", default = false, volume = 30, muted = false } },
        },
    })
    local level = labelled(ui, "slider", "Volume of Firefox")
    h.expect(tonumber(level.value)).equals(30)
    level:press("ArrowUp")
    labelled(ui, "button", "Mute Firefox"):click()
    local calls = ui:calls("mesh.audio-devices")
    h.expect(calls[1].method).equals("set_volume")
    h.expect(calls[1].args.id).equals(70)
    h.expect(calls[#calls].method).equals("set_muted")
    -- The page lists the outputs itself, so the mixer does not repeat them.
    h.expect(ui:query({ role = "radio", name = "Headset" })).missing()
    h.expect(ui:diagnostics()).count(0)
end)

test("the sound page without device support shows no mixer", function(h)
    local ui = open(h, "Sound", { ["mesh.audio"] = { percent = 40, muted = false }, ["mesh.audio-devices"] = { available = false } })
    h.expect(ui:text()).lacks("Per-application volume")
    h.expect(ui:diagnostics()).count(0)
end)

local function sound_services()
    return {
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.sounds"] = { available = true, theme = "@mesh/sounds-calm", cues = { "dialog-error", "notification" } },
    }
end

test("the sound page previews cues and picks a sound theme from the keyboard", function(h)
    local ui = open(h, "Sound", sound_services())
    -- The shell itself serves mesh.theme here, so the choice really is stored.
    local function chosen()
        for _, el in ui:all({ role = "radio" }) do
            if el.checked and (el.name == "Glass" or el.name:find("Match the desktop", 1, true)) then return el.name end
        end
        return nil
    end
    h.expect(chosen() or "").contains("Match the desktop (")
    ui:find({ role = "radio", name = "Glass" }):press("Enter")
    h.advance(300)
    h.expect(chosen()).equals("Glass")
    -- Only what the theme resolves can be previewed.
    h.expect(ui:query({ role = "button", name = "Email" })).missing()
    ui:find({ role = "button", name = "Error" }):press("Enter")
    local calls = ui:calls("mesh.sounds")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("preview")
    h.expect(calls[1].args.cue).equals("dialog-error")
    h.expect(ui:diagnostics()).count(0)
end)

test("notification sounds start on and interaction sounds start off", function(h)
    local ui = open(h, "Sound", sound_services())
    for name, on in { ["Play sounds"] = true, Notifications = true, ["Warnings and alarms"] = true,
        ["Volume and brightness"] = false, Windows = false, ["Sign-in and lock"] = false } do
        h.expect(labelled(ui, "switch", name).checked).equals(on)
    end
    labelled(ui, "switch", "Windows"):click()
    local calls = ui:calls("mesh.settings")
    h.expect(calls[#calls].method).equals("set_provider_setting")
    h.expect(calls[#calls].args.field).equals("window_enabled")
    h.expect(calls[#calls].args.value).equals(true)
    -- Moving the output volume leaves the sound to the provider.
    labelled(ui, "slider", "Output volume"):press("ArrowUp")
    h.expect(ui:calls("mesh.sounds")).count(0)
end)

test("a changed glass strength is kept as a custom style", function(h)
    local ui = h.mount({ theme = "@glass/liquid-theme", width = 1200, output = { width = 1320, height = 900 } })
    h.advance(200)
    ui:find({ role = "tab", name = "Appearance" }):click()
    h.advance(300)
    h.expect(ui:find({ role = "radio", name = "Theme" }).checked).equals(true)
    labelled(ui, "slider", "Blur strength"):press("ArrowRight")
    h.advance(400)
    h.expect(ui:find({ role = "radio", name = "Theme" }).checked).equals(false)
    h.expect(tonumber(labelled(ui, "slider", "Blur strength").value)).above(0)
end)

test("a service the open page does not show costs no frame", function(h)
    local services = input_service()
    services["mesh.power"] = { available = true, percent = 50, charging = false }
    services["mesh.notifications"] = { available = true, dnd = false, notifications = {} }
    local ui = open(h, "Mouse & Touchpad", services)
    h.advance(1000)
    local step = 0
    local m = ui:measure("services of other pages change", function()
        step += 1
        h.service("mesh.power", { percent = 50 - step })
        h.service("mesh.notifications", { dnd = step % 2 == 1 })
    end)
    h.expect(m.frames.max).equals(0)
end)

test("the pages work in Slovak and in a narrow window", function(h)
    for _, tab in { "Zvuk", "Aplikácie", "Prístupnosť", "Súkromie a bezpečnosť" } do
        local ui = open(h, tab, installed(14), SLOVAK, 620)
        for _, line in { ui:text() } do h.expect(line).lacks("!!") end
        for _, el in ui:all({ role = "button" }) do
            h.expect(el.rect.x + el.rect.width <= 621).truthy()
        end
        h.expect(ui:diagnostics()).count(0)
    end
end)

test("typing a new key order survives another keyboard setting changing", function(h)
    local ui = open(h, "Keyboard")
    ui:find({ role = "text-input", name = "Key priority" }):type("zz")
    h.advance(100)
    local before = labelled(ui, "text-input", "Key priority").value
    ui:find({ role = "radio", name = "Bottom left" }):click()
    h.advance(400)
    h.expect(labelled(ui, "text-input", "Key priority").value).equals(before)
end)

test("a write replaced by a newer one is not a failure", function(h)
    h.expect(outcome.failed({ status = "superseded", result = { ok = false, error = "throttled by a newer invocation" } })).equals(false)
    h.expect(outcome.failed({ status = "failed", result = { ok = false, error = "superseded by a later write to the same setting" } })).equals(false)
    h.expect(outcome.failed({ status = "timed_out" })).equals(true)
    h.expect(outcome.failed({ status = "completed", result = { ok = false } })).equals(true)
    h.expect(outcome.failed({ status = "applied", result = { ok = true } })).equals(false)
    h.expect(outcome.failed(nil)).equals(true)
end)

test("search text folds Slovak letters", function(h)
    h.expect(search.fold("ŠTVRŤ Ľahká čiara")).equals("stvrt lahka ciara")
    h.expect(search.matches("Európa/Žilina", "zil")).equals(true)
end)

test("Privacy turns the administrator access dialog off and on", function(h)
    local ui = open(h, "Privacy & Security")
    local switch = labelled(ui, "switch", "Ask for administrator access")
    h.expect(switch.checked).equals(true)
    switch:click()
    h.advance(300)
    h.expect(labelled(ui, "switch", "Ask for administrator access").checked).equals(false)
    local calls = ui:calls("mesh.settings")
    h.expect(calls[#calls].method).equals("set_auth_agent_enabled")
    h.expect(calls[#calls].args.enabled).equals(false)
end)

test("the sound page routes an application independently of the default output", function(h)
    local ui = open(h, "Sound", {
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.audio-devices"] = {
            available = true, can_route = true, sources = {},
            sinks = { { id = 40, name = "Speakers", default = true, volume = 40, muted = false }, { id = 41, name = "Headset", default = false, volume = 40, muted = false } },
            streams = { { id = 70, name = "Firefox", default = false, volume = 30, muted = false, playback = true, output_id = 40 } },
        },
    })
    local route = ui:find({ role = "button", name = "Output for Firefox" })
    h.expect(route.attrs["aria-description"]).equals("Speakers")
    route:scroll_into_view()
    h.advance(350)
    ui:find({ role = "button", name = "Output for Firefox" }):tap()
    h.advance(400)
    h.reply("mesh.audio-devices", "set_output", { ok = true })
    ui:find({ role = "radio", name = "Headset" }):tap()
    h.advance(200)
    local calls = ui:calls("mesh.audio-devices")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_output")
    h.expect(calls[1].args).equals({ stream_ids = { 70 }, sink_id = 41 })
    h.expect(ui:diagnostics()).count(0)
end)

test("keyboard priority is saved before reassigning automatic shortcuts", function(h)
    local ui = open(h, "Keyboard", {}, { shell = { keyboard = { key_priority = "" } } })
    local field = ui:find({ role = "text-input", name = "Key priority" })
    field:type("zxy")
    ui:find({ role = "button", name = "Reassign automatic keys" }):click()
    h.advance(500)
    local calls = ui:calls("mesh.keybinds")
    h.expect(calls).count(2)
    h.expect(calls[1].method).equals("set_option")
    h.expect(calls[1].args).equals({ name = "key_priority", value = "zxy" })
    h.expect(calls[2].method).equals("reassign")
    h.expect(ui:text()).contains("Automatic keys reassigned.")
end)

test("keyboard priority rejects a list made only of separators", function(h)
    local ui = open(h, "Keyboard", {}, { shell = { keyboard = { key_priority = "" } } })
    local field = ui:find({ role = "text-input", name = "Key priority" })
    field:type("  ,,")
    ui:find({ role = "button", name = "Reassign automatic keys" }):click()
    h.advance(200)
    h.expect(ui:calls("mesh.keybinds")).count(0)
    h.expect(ui:text()).contains("Enter at least one key.")
end)

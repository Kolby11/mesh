local test = require("mesh.test")

local function services(overrides)
    local state = {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, windows = 1 }, { id = 2, windows = 0 } },
        },
        ["mesh.media"] = {
            title = "Blue Monday",
            artist = "New Order",
            player = "mpv",
            playback_state = "playing",
            position = 60,
            length = 240,
        },
        ["mesh.audio"] = { percent = 42, muted = false },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.network"] = { kind = "wifi", connected = true, ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.notifications"] = { notifications = {} },
    }
    for key, value in overrides or {} do
        state[key] = value
    end
    return { services = state }
end

-- These controls hold visible text, which the accessible name prefers, so the
-- derived label is read from the attribute.
local function named(ui, class)
    return ui:all({ class = class })[1].attrs["aria-label"]
end

local function lit(ui)
    local count = 0
    for _, led in ui:all({ class = "deck-ladder-led", hidden = true }) do
        if table.find(led.classes, "deck-ladder-led-on") then
            count += 1
        end
    end
    return count
end

test("the workspace keys follow the prop and the window manager", function(h)
    local ui = h.mount(services())
    local keys = ui:all({ class = "deck-ws-key" })
    h.expect(keys).count(6)
    h.expect(keys[1].attrs["aria-label"]).equals("Workspace 1")
    h.expect(keys[1].pressed).falsy()
    h.expect(keys[2].pressed).truthy()
    h.service("mesh.wm", { active_workspace = 1 })
    keys = ui:all({ class = "deck-ws-key" })
    h.expect(keys[1].pressed).truthy()
    h.expect(keys[2].pressed).falsy()
    keys[3]:click()
    local calls = ui:calls("mesh.wm")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("focus_workspace")
    h.expect(ui:diagnostics()).count(0)
end)

test("the workspace_keys prop sets how many keys the deck has", function(h)
    local options = services()
    options.props = { workspace_keys = 3 }
    local ui = h.mount(options)
    h.expect(ui:all({ class = "deck-ws-key" })).count(3)
end)

test("the cassette label names the track and falls back without one", function(h)
    local ui = h.mount(services())
    h.expect(ui:text()).contains("Blue Monday").contains("New Order")
    h.expect(named(ui, "deck-tkey-play")).equals("Pause")
    h.service("mesh.media", { playback_state = "paused", artist = "" })
    h.expect(ui:text()).contains("mpv")
    h.expect(named(ui, "deck-tkey-play")).equals("Play")
    h.service("mesh.media", { title = "" })
    h.expect(ui:text()).contains("No tape").contains("INSERT A PLAYER").lacks("Blue Monday")
    h.expect(ui:find({ class = "deck-tkey-play" }).disabled).truthy()
end)

test("scrolling up over the volume meter raises it and scrolling down lowers it", function(h)
    local ui = h.mount(services())
    ui:find({ role = "button", class = "deck-meter" }):wheel(1)
    ui:find({ role = "button", class = "deck-meter" }):wheel(-1)
    h.expect(ui:calls("mesh.audio")[1].method).equals("volume_up")
    h.expect(ui:calls("mesh.audio")[2].method).equals("volume_down")
end)

test("the volume meter reports level, mute and a missing service", function(h)
    local ui = h.mount(services())
    h.expect(named(ui, "deck-meter")).equals("Volume 42%, click to mute")
    h.expect(ui:text()).contains("42%")
    h.service("mesh.audio", { muted = true })
    h.expect(named(ui, "deck-meter")).equals("Muted at 42%, click to unmute")
    h.expect(ui:text()).contains("MUTE")
    h.service("mesh.audio", { muted = false, percent = 70 })
    h.expect(named(ui, "deck-meter")).equals("Volume 70%, click to mute")
end)

test("the battery meter reports charge, charging and mains power", function(h)
    local ui = h.mount(services())
    h.expect(named(ui, "deck-meter-static")).equals("Battery 64%")
    h.expect(ui:text()).contains("64%").contains("BATT")
    h.service("mesh.power", { charging = true })
    h.expect(named(ui, "deck-meter-static")).equals("Charging, 64%")
    h.expect(ui:text()).contains("CHG")
    h.service("mesh.power", { charging = false, level = 0, energy_full_watt_hours = 0 })
    h.expect(named(ui, "deck-meter-static")).equals("On mains power")
    h.expect(ui:text()).contains("AC").contains("LINE")
end)

test("the signal ladder follows the connection", function(h)
    local ui = h.mount(services())
    h.expect(named(ui, "deck-signal")).equals("Attic · 55%")
    h.expect(ui:text()).contains("WIFI")
    h.expect(lit(ui)).equals(3)
    h.service("mesh.network", { kind = "ethernet" })
    h.expect(named(ui, "deck-signal")).equals("Wired connection")
    h.expect(lit(ui)).equals(5)
    h.service("mesh.network", { connected = false, kind = "none" })
    h.expect(named(ui, "deck-signal")).equals("Offline")
    h.expect(ui:text()).contains("OFF")
    h.expect(lit(ui)).equals(0)
end)

test("the memo lamp counts notifications", function(h)
    local ui = h.mount(services())
    h.expect(named(ui, "deck-memo")).equals("ALERTS")
    h.expect(ui:text()).contains("00")
    h.service("mesh.notifications", { notifications = {
        { id = 1, app_name = "Mail", summary = "One", body = "" },
        { id = 2, app_name = "Mail", summary = "Two", body = "" },
    } })
    h.expect(named(ui, "deck-memo")).equals("2 notifications")
    h.expect(ui:text()).contains("02")
end)

test("the counter switches between the time and the date", function(h)
    local ui = h.mount(services())
    local counter = ui:find({ class = "deck-counter" })
    h.expect(counter.attrs["aria-label"]).contains("Show the date")
    local before = ui:find({ class = "deck-lcd-text" }).text
    counter:click()
    h.expect(named(ui, "deck-counter")).contains("Show the time")
    h.expect(ui:find({ class = "deck-lcd-text" }).text).differs(before)
    ui:find({ class = "deck-counter" }):click()
    h.expect(ui:find({ class = "deck-lcd-text" }).text).equals(before)
end)

test("the deck reads in Slovak", function(h)
    local options = services()
    options.settings = { shell = { i18n = { locale = "sk" } } }
    local ui = h.mount(options)
    h.expect(named(ui, "deck-meter")).differs("Volume 42%, click to mute").contains("42")
    h.expect(ui:diagnostics()).count(0)
end)

test("the session menu asks before acting and the memo list shows alerts", function(h)
    local options = services()
    options.services["mesh.session"] = {}
    options.services["mesh.notifications"] = { notifications = {
        { id = 7, app_name = "Mail", summary = "Tape ready", body = "" },
    } }
    local ui = h.mount(options)
    h.advance(600)
    ui:find({ ref = "deckPower" }):tap()
    ui:find({ role = "button", name = "RESTART" }):click()
    h.expect(ui:text()).contains("RESTART NOW?")
    h.expect(ui:calls("mesh.session")).count(0)
    ui:all({ class = "deck-session-key-off" })[1]:click()
    h.expect(ui:calls("mesh.session")[1].method).equals("reboot")
    ui:find({ ref = "deckMemo" }):tap()
    h.expect(ui:text()).contains("Tape ready").contains("MAIL")
end)

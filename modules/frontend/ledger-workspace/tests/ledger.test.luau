local test = require("mesh.test")

local GIB = 1073741824

local function services()
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 0 } },
        },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.device"] = { hostname = "attic" },
        ["mesh.media"] = {
            title = "Blue Monday", artist = "New Order", player = "mpv",
            playback_state = "paused", position = 60, length = 240,
        },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50, time_remaining_minutes = 125 },
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.notifications"] = { notifications = {} },
        ["mesh.system"] = { cpu = 25, memory_used = 8 * GIB, memory_total = 16 * GIB, uptime = 27 * 3600 + 5 * 60 },
    }
end

local function mount(h, options)
    options = options or {}
    options.services = options.services or services()
    local ui = h.mount(options)
    h.advance(600)
    return ui
end

test("the entries report the machine", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("Account of attic").contains("2 h 05 m remaining").contains("Attic")
        .contains("8.0").contains("of 16 GB").contains("27:05")
    h.expect(ui:find({ ref = "volumeButton" }).attrs["aria-label"]).equals("Volume 40 percent; click to mute")
    h.service("mesh.device", { hostname = "" })
    h.service("mesh.power", { charging = true, time_to_full_minutes = 0 })
    h.service("mesh.network", { kind = "ethernet", interface_name = "eth0" })
    h.expect(ui:text()).contains("Day book").contains("Charging").contains("Wired eth0")
    h.service("mesh.power", { charging = false, level = 0, energy_full_watt_hours = 0 })
    h.service("mesh.system", { available = false })
    h.expect(ui:text()).lacks("Battery").lacks("Memory in use")
    h.expect(ui:diagnostics()).count(0)
end)

test("the tabs follow the window manager and focus on click", function(h)
    local ui = mount(h)
    local tabs = ui:all({ class = "ledger-tab" })
    h.expect(tabs).count(5)
    h.expect(tabs[2].pressed).truthy()
    h.service("mesh.wm", { active_workspace = 1 })
    tabs = ui:all({ class = "ledger-tab" })
    h.expect(tabs[1].pressed).truthy()
    tabs[3]:click()
    h.expect(ui:calls("mesh.wm")[1].method).equals("focus_workspace")
    h.expect(ui:calls("mesh.wm")[1].args.id).equals(3)
end)

test("the volume entry mutes on click", function(h)
    local ui = mount(h)
    ui:find({ ref = "volumeButton" }):click()
    h.expect(ui:calls("mesh.audio")[1].method).contains("mute")
    h.service("mesh.audio", { muted = true })
    h.expect(ui:text()).contains("void")
end)

test("the wheel over the volume entry turns it up and down", function(h)
    local ui = mount(h)
    ui:find({ ref = "volumeButton" }):wheel(1)
    ui:find({ ref = "volumeButton" }):wheel(-1)
    h.expect(ui:calls("mesh.audio")[1].method).equals("volume_up")
    h.expect(ui:calls("mesh.audio")[2].method).equals("volume_down")
end)

test("the record entry shows the track and drives the player", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("Blue Monday").contains("New Order").contains("rest").contains("1:00")
    ui:find({ role = "button", name = "Next track" }):click()
    ui:find({ role = "button", name = "Play or pause" }):click()
    local calls = ui:calls("mesh.media")
    h.expect(calls[1].method).equals("next")
    h.expect(calls[2].method).equals("play_pause")
    h.service("mesh.media", { title = "" })
    h.expect(ui:text()).lacks("Blue Monday")
    h.expect(ui:query({ role = "button", name = "Next track" })).missing()
end)

test("the record entry's time runs while the track plays", function(h)
    local ui = mount(h)
    h.service("mesh.media", { playback_state = "playing", updated_at = h.now() })
    h.advance(5000)
    h.expect(ui:text()).lacks("1:00")
end)

test("the letters entry unfolds, strikes and holds", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("Nothing outstanding")
    h.service("mesh.notifications", { notifications = {
        { id = 7, app_name = "Mail", summary = "Lunch", body = "", time = h.now() },
    } })
    h.expect(ui:text()).contains("Awaiting reply").lacks("Lunch")
    for _, row in ui:all({ class = "ledger-row-action" }) do
        if string.find(row.attrs["aria-label"] or "", "letters received", 1, true) then row:click() end
    end
    h.expect(ui:text()).contains("Lunch")
    ui:find({ class = "ledger-subentry", tag = "button" }):click()
    h.expect(ui:calls("mesh.notifications")[1].method).equals("dismiss")
    h.expect(ui:calls("mesh.notifications")[1].args.id).equals(7)
    ui:find({ role = "button", name = "HOLD POST" }):click()
    h.expect(ui:text()).contains("Held: do not disturb")
end)

test("a hold on the post can be released with no letters", function(h)
    local state = services()
    state["mesh.notifications"] = { notifications = {}, dnd = true }
    local ui = mount(h, { services = state })
    h.expect(ui:text()).contains("Held: do not disturb")
    for _, row in ui:all({ class = "ledger-row-action" }) do
        if string.find(row.attrs["aria-label"] or "", "letters received", 1, true) then row:click() end
    end
    local hold = ui:find({ role = "button", name = "HOLD POST" })
    h.expect(hold.pressed).truthy()
    hold:click()
    h.expect(ui:calls("mesh.notifications")).count(1)
    h.expect(ui:text()).contains("Nothing outstanding")
end)

test("the ledger reads in Slovak", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:text()).contains("Blue Monday").lacks("Volume").lacks("Letters received")
    h.expect(ui:diagnostics()).count(0)
end)

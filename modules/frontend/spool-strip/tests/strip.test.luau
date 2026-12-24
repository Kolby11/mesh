local test = require("mesh.test")

local function services()
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            active_window = { title = "Quarterly notes", app_id = "editor" },
            workspaces = { { id = 1, name = "", windows = 3 }, { id = 2, name = "", windows = 1 } },
        },
        ["mesh.media"] = {
            title = "Blue Monday", artist = "New Order", player = "mpv",
            playback_state = "paused", position = 60, length = 240,
        },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.notifications"] = { notifications = {} },
        ["mesh.session"] = {},
    }
end

local function mount(h, options)
    options = options or {}
    options.services = options.services or services()
    options.width = 1920
    local ui = h.mount(options)
    h.advance(600)
    return ui
end

test("the frames follow the window manager and focus on click", function(h)
    local ui = mount(h)
    local frames = ui:all({ class = "strip-frame" })
    h.expect(frames).count(6)
    h.expect(frames[1].attrs["aria-label"]).equals("Workspace 1")
    h.expect(frames[2].pressed).truthy()
    h.expect(ui:text()).contains("Quarterly notes")
    h.service("mesh.wm", { active_workspace = 1, active_window = { title = "Terminal", app_id = "term" } })
    frames = ui:all({ class = "strip-frame" })
    h.expect(frames[1].pressed).truthy()
    h.expect(ui:text()).contains("Terminal").lacks("Quarterly notes")
    frames[4]:click()
    local calls = ui:calls("mesh.wm")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("focus_workspace")
    h.expect(calls[1].args.id).equals(4)
    h.expect(ui:diagnostics()).count(0)
end)

test("the frames prop sets the shortest run", function(h)
    local ui = h.mount({ services = services(), props = { frames = 3 } })
    h.expect(ui:all({ class = "strip-frame" })).count(3)
end)

test("the reel shows the track and drives the player", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("INTERMISSION").contains("Blue Monday").contains("New Order")
    ui:find({ role = "button", name = "Roll the reel" }):click()
    ui:find({ role = "button", name = "Next track" }):click()
    ui:find({ role = "button", name = "Previous track" }):click()
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("play_pause")
    h.expect(calls[2].method).equals("next")
    h.expect(calls[3].method).equals("previous")
    h.service("mesh.media", { playback_state = "playing", artist = "" })
    h.expect(ui:text()).contains("NOW SHOWING").contains("mpv")
    h.expect(ui:query({ role = "button", name = "Stop the reel" })).exists()
    h.service("mesh.media", { title = "" })
    h.expect(ui:text()).contains("THEATRE DARK").contains("No feature")
    h.expect(ui:find({ role = "button", name = "Next track" }).disabled).truthy()
end)

test("the film edge reports battery, network and volume", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("BAT 64%").contains("WIFI ATTIC 55").contains("VOL 40")
    h.service("mesh.power", { charging = true, level = 70 })
    h.service("mesh.network", { kind = "ethernet" })
    h.service("mesh.audio", { muted = true })
    h.expect(ui:text()).contains("CHG 70%").contains("LAN").contains("VOL MUTE")
    h.service("mesh.power", { charging = false, level = 0, energy_full_watt_hours = 0 })
    h.service("mesh.network", { kind = "none" })
    h.service("mesh.audio", { available = false })
    h.expect(ui:text()).contains("▸  AC").contains("NO SIGNAL").contains("NO AUDIO")
end)

test("the timecode switches between the time and the date", function(h)
    local ui = mount(h)
    local function code()
        return ui:find({ class = "strip-timecode" })
    end
    h.expect(code().attrs["aria-label"]).contains("Show the date")
    local before = ui:find({ class = "strip-timecode-value" }).text
    code():click()
    h.expect(code().attrs["aria-label"]).contains("Show the time")
    h.expect(ui:find({ class = "strip-timecode-value" }).text).differs(before)
    code():click()
    h.expect(ui:find({ class = "strip-timecode-value" }).text).equals(before)
end)

test("the end card asks before it acts", function(h)
    local ui = mount(h)
    ui:find({ ref = "spoolPower" }):tap()
    ui:find({ role = "button", name = "Restart" }):click()
    h.expect(ui:text()).contains("Restart now?")
    ui:find({ role = "button", name = "Cancel" }):click()
    ui:find({ role = "button", name = "Shut down" }):click()
    h.expect(ui:calls("mesh.session")).count(0)
    ui:find({ role = "button", name = "Roll credits" }):click()
    h.expect(ui:calls("mesh.session")).count(1)
    h.expect(ui:calls("mesh.session")[1].method).equals("poweroff")
end)

test("the end card is dead without a session service", function(h)
    local ui = mount(h)
    h.service("mesh.session", { available = false })
    ui:find({ ref = "spoolPower" }):tap()
    h.expect(ui:find({ role = "button", name = "Restart" }).disabled).truthy()
end)

test("the strip reads in Slovak", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:all({ class = "strip-frame" })[1].attrs["aria-label"]).differs("Workspace 1").contains("1")
    ui:find({ ref = "spoolPower" }):tap()
    h.expect(ui:text()).contains("Blue Monday").lacks("INTERMISSION").lacks("THE END?")
    h.expect(ui:diagnostics()).count(0)
end)

for _, width in { 1280, 1366, 1920 } do
    test("the reel keeps clear of the keys at " .. width, function(h)
        local ui = h.mount({ services = services(), width = width, output = { width = width, height = 768 } })
        h.advance(300)
        local reel = ui:find({ class = "strip-reel" }).rect
        h.expect(reel.width).equals(112)
        local tails = ui:all({ class = "strip-tail" })
        h.expect(tails).count(2)
        h.expect(reel.x + reel.width <= tails[1].rect.x).truthy()
        h.expect(tails[2].rect.x + tails[2].rect.width <= width).truthy()
        local showing = ui:find({ class = "strip-showing" }).rect
        h.expect(showing.x + showing.width <= reel.x).truthy()
    end)
end

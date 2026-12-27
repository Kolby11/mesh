local test = require("mesh.test")

local function services()
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 0 } },
        },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.media"] = { title = "Blue Monday", artist = "New Order", player = "mpv", playback_state = "paused" },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.notifications"] = { notifications = {} },
    }
end

local function open_margin(h, settings)
    local ui = h.mount({ services = services(), settings = settings })
    h.advance(200)
    ui:find({ ref = "marginStrip" }):hover()
    h.advance(1000)
    return ui
end

test("the strip ticks the workspaces and opens the drawer on hover", function(h)
    local ui = h.mount({ services = services() })
    h.expect(ui:all({ class = "pm-tick" })).count(5)
    h.expect(ui:all({ class = "pm-tick-active" })).count(1)
    h.expect(ui:text()).lacks("PLACES")
    ui:find({ ref = "marginStrip" }):hover()
    h.advance(500)
    h.expect(ui:text()).contains("PLACES")
    h.expect(ui:find({ class = "pm-popover" }).name).equals("Margin")
    h.expect(ui:all({ class = "pm-place-text", hidden = true })[2].attrs.content).equals("ii")
    h.expect(ui:diagnostics()).count(0)
end)

for _, case in {
    { edge = "left", height = 720 },
    { edge = "right", height = 1080 },
    { edge = "left", height = 1440 },
    { edge = "left", height = 600 },
    { edge = "right", height = 360 },
} do
    test("the " .. case.edge .. " drawer fits a " .. case.height .. "px display", function(h)
        local ui = h.mount({
            output = { width = 1920, height = case.height },
            safe_area = { top = 32, bottom = 20 },
            settings = { ["@mesh/paper-margin#test"] = { surface = { anchor = case.edge } } },
        })
        local available = case.height - 32 - 20
        local strip = ui:find({ ref = "marginStrip" })
        h.expect(strip.rect.height).equals(available)
        strip:hover()
        h.advance(250)
        local drawer = ui:find({ class = "pm-inner" }).rect
        local foot = ui:find({ class = "pm-foot" }).rect
        h.expect(drawer.height).equals(available)
        h.expect(foot.y + foot.height <= drawer.y + available).truthy()
        h.expect(ui:find({ class = "pm-body" }).rect.height >= 120).truthy()
        h.expect(ui:diagnostics()).count(0)
    end)
end

test("the places follow the window manager and focus on click", function(h)
    local ui = open_margin(h)
    h.expect(ui:all({ class = "pm-place" })[2].pressed).truthy()
    h.service("mesh.wm", { active_workspace = 1 })
    local places = ui:all({ class = "pm-place" })
    h.expect(places[1].name).equals("Workspace 1")
    h.expect(places[1].pressed).truthy()
    h.expect(places[2].pressed).falsy()
    places[3]:click()
    h.expect(ui:calls("mesh.wm")[1].method).equals("focus_workspace")
    h.expect(ui:calls("mesh.wm")[1].args.id).equals(3)
end)

test("the sound section sets, mutes and reports a missing device", function(h)
    local ui = open_margin(h)
    h.expect(ui:text()).contains("40%")
    ui:find({ role = "slider", name = "Volume" }):press("ArrowUp")
    h.expect(ui:calls("mesh.audio")[1].method).equals("set_volume")
    h.service("mesh.audio", { muted = true })
    h.expect(ui:text()).contains("muted")
    ui:find({ role = "button", name = "Unmute" }):click()
    h.expect(ui:calls("mesh.audio")[2].method).contains("mute")
    h.service("mesh.audio", { available = false })
    h.expect(ui:text()).contains("No sound device.")
end)

test("the listening section drives the player", function(h)
    local ui = open_margin(h)
    h.expect(ui:text()).contains("Blue Monday").contains("New Order")
    ui:find({ role = "button", name = "Play" }):click()
    ui:find({ role = "button", name = "Next" }):click()
    local calls = ui:calls("mesh.media")
    h.expect(calls[1].method).equals("play_pause")
    h.expect(calls[2].method).equals("next")
    h.service("mesh.media", { title = "" })
    h.expect(ui:text()).contains("Silence").lacks("Blue Monday")
    h.expect(ui:query({ role = "button", name = "Next" })).missing()
end)

test("the state section follows the battery and the network", function(h)
    local ui = open_margin(h)
    h.expect(ui:text()).contains("Battery at 64%").contains("Attic, signal 55%")
    h.service("mesh.power", { charging = true, level = 70 })
    h.service("mesh.network", { kind = "ethernet" })
    h.expect(ui:text()).contains("Battery at 70%, charging").contains("Wired network")
    h.service("mesh.power", { charging = false, level = 0, energy_full_watt_hours = 0 })
    h.service("mesh.network", { kind = "none" })
    h.expect(ui:text()).contains("Not connected").lacks("Battery")
end)

test("the letters section counts and holds notifications", function(h)
    local ui = open_margin(h)
    h.expect(ui:text()).contains("0 letters")
    h.service("mesh.notifications", { notifications = { { id = 1, app_name = "Mail", summary = "One", body = "" } } })
    h.expect(ui:text()).contains("One letter")
    ui:find({ role = "button", name = "Hold" }):click()
    h.expect(ui:calls("mesh.notifications")[1].method).equals("set_dnd")
    h.expect(ui:find({ role = "button", name = "Release" }).pressed).truthy()
end)

test("the margin reads in Slovak", function(h)
    local ui = open_margin(h, { shell = { i18n = { locale = "sk" } } })
    h.expect(ui:text()).contains("Listy: 0").contains("Blue Monday").lacks("PLACES")
    h.expect(ui:diagnostics()).count(0)
end)

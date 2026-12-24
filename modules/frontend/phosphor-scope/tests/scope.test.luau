local test = require("mesh.test")

-- The radar's captions are decoration, hidden from assistive technology.
local function caption(ui, class)
    return ui:find({ class = class, hidden = true }).attrs.content
end

local function services()
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 3 }, { id = 2, name = "", windows = 0 } },
        },
        ["mesh.system"] = { cpu = 25, cpu_history = { 10, 20, 30 } },
        ["mesh.media"] = {
            title = "Blue Monday",
            artist = "New Order",
            player = "mpv",
            playback_state = "paused",
            position = 60,
            length = 240,
        },
    }
end

test("the radar plots workspaces and focuses the one clicked", function(h)
    local ui = h.mount({ services = services() })
    local blips = ui:all({ class = "ps-blip" })
    h.expect(blips).count(5)
    h.expect(blips[1].name).equals("Workspace 1, 3 windows")
    h.expect(blips[2].name).equals("Workspace 2, empty")
    h.expect(blips[2].pressed).truthy()
    h.expect(caption(ui, "ps-hub-small")).equals("1/5 CONTACTS")
    h.expect(caption(ui, "ps-hub-big")).equals("02")
    h.service("mesh.wm", { active_workspace = 1, workspaces = { { id = 6, name = "", windows = 2 } } })
    blips = ui:all({ class = "ps-blip" })
    h.expect(blips).count(6)
    h.expect(blips[1].pressed).truthy()
    h.expect(blips[6].name).equals("Workspace 6, 2 windows")
    blips[3]:click()
    local calls = ui:calls("mesh.wm")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("focus_workspace")
    h.expect(calls[1].args.id).equals(3)
    h.expect(ui:diagnostics()).count(0)
end)

test("the radar and the load trace say when their services are missing", function(h)
    local ui = h.mount({ services = {
        ["mesh.wm"] = { available = false },
        ["mesh.system"] = { available = false },
        ["mesh.media"] = { available = false },
    } })
    h.expect(ui:text()).contains("CH2 CPU --").contains("NO SIGNAL").contains("--:-- / --:--")
    h.expect(caption(ui, "ps-hub-small")).equals("NO CONTACT")
    h.expect(ui:find({ role = "button", name = "Play" }).disabled).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("the second channel follows the processor", function(h)
    local ui = h.mount({ services = services() })
    h.expect(ui:text()).contains("CH2 CPU 25%")
    h.service("mesh.system", { cpu = 80 })
    h.expect(ui:text()).contains("CH2 CPU 80%")
end)

test("the scope shows the track and drives the player", function(h)
    local ui = h.mount({ services = services() })
    h.expect(ui:text()).contains("Blue Monday").contains("New Order").contains("01:00 / 04:00").contains("HOLD")
    ui:find({ role = "button", name = "Play" }):click()
    ui:find({ role = "button", name = "Next track" }):click()
    ui:find({ role = "button", name = "Previous track" }):click()
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("play_pause")
    h.expect(calls[2].method).equals("next")
    h.expect(calls[3].method).equals("previous")
    h.service("mesh.media", { title = "Ceremony", artist = "" })
    h.expect(ui:text()).contains("Ceremony").contains("Unknown artist")
end)

test("the position and the trace advance while a track plays", function(h)
    local ui = h.mount({ services = services() })
    h.service("mesh.media", { playback_state = "playing", updated_at = h.now() })
    h.expect(ui:text()).contains("RUN")
    local wave = ui:find({ class = "ps-trace", hidden = true }).attrs.points
    h.advance(5000)
    h.expect(ui:text()).lacks("01:00 / 04:00").contains(" / 04:00")
    h.expect(ui:find({ class = "ps-trace", hidden = true }).attrs.points).differs(wave)
end)

test("the scope reads in Slovak", function(h)
    local ui = h.mount({ services = services(), settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:all({ class = "ps-blip" })[1].name).differs("Workspace 1, 3 windows").contains("1").contains("3")
    h.expect(caption(ui, "ps-hub-small")).lacks("CONTACTS").contains("1/5")
    h.expect(ui:diagnostics()).count(0)
end)

test("radar captions grow when the radar is scaled down", function(h)
    local ui = h.mount({ services = services(), output = { width = 1366, height = 768 } })
    h.advance(300)
    local bearings = ui:all({ class = "ps-bearing", hidden = true })
    h.expect(bearings).count(4)
    for _, bearing in bearings do
        h.expect(bearing.rect.height).equals(20)
    end
    h.expect(ui:diagnostics()).count(0)
end)

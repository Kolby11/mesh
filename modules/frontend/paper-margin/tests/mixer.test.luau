local test = require("mesh.test")

local DEVICES = "mesh.audio-devices"

local function playing(count)
    local streams = {
        { id = 70, name = "Firefox", default = false, volume = 30, muted = false },
        { id = 71, name = "Spotify", default = false, volume = 80, muted = true },
    }
    for index = 3, count or 2 do
        table.insert(streams, { id = 100 + index, name = "Player " .. index, default = false, volume = 50, muted = false })
    end
    return {
        available = true,
        sinks = { { id = 40, name = "Speakers", default = true, volume = 40, muted = false } },
        sources = {},
        streams = streams,
    }
end

local function reaches_each_application(h, ui)
    h.expect(tonumber(ui:find({ role = "slider", name = "Volume of Firefox" }).value)).equals(30)
    ui:find({ role = "slider", name = "Volume of Firefox" }):press("ArrowUp")
    ui:find({ role = "button", name = "Unmute Spotify" }):click()
    local calls = ui:calls(DEVICES)
    h.expect(calls).count(2)
    h.expect(calls[1].args).equals({ id = 70, percent = 35 })
    h.expect(calls[1].status).equals("completed")
    h.expect(calls[2].args).equals({ id = 71, muted = false })
    h.expect(ui:diagnostics()).count(0)
end

local function within(inner, outer)
    return inner.y >= outer.y - 0.5 and inner.y + inner.height <= outer.y + outer.height + 0.5
end

local function drawer(h, count)
    local ui = h.mount({
        services = {
            ["mesh.audio"] = { percent = 40, muted = false },
            ["mesh.media"] = { title = "Blue Monday", artist = "New Order", player = "mpv", playback_state = "paused" },
            ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
            [DEVICES] = playing(count),
        },
    })
    h.advance(200)
    ui:find({ ref = "marginStrip" }):hover()
    h.advance(1000)
    return ui
end

test("the sound section unfolds each application's volume and mute", function(h)
    local ui = drawer(h)
    h.expect(ui:query({ role = "slider", name = "Volume of Firefox" })).missing()
    ui:find({ role = "button", name = "By application" }):tap()
    h.advance(200)
    reaches_each_application(h, ui)
end)

test("the drawer keeps its foot with many applications", function(h)
    local ui = drawer(h, 14)
    local function foot_fits()
        return within(ui:find({ class = "pm-foot" }).rect, ui:find({ class = "pm-inner" }).rect)
    end
    h.expect(foot_fits()).truthy()
    ui:find({ role = "button", name = "By application" }):click()
    h.advance(200)
    h.expect(foot_fits()).truthy()
end)

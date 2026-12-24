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

test("the LEVEL key opens each application's volume and mute", function(h)
    local ui = h.mount({ services = { ["mesh.audio"] = { percent = 42, muted = false }, [DEVICES] = playing(14) } })
    h.advance(600)
    h.expect(ui:query({ role = "slider", name = "Volume of Firefox" })).missing()
    ui:find({ role = "button", name = "Per-application volume" }):tap()
    h.advance(400)
    h.expect(ui:popups()).count(1)
    h.expect(ui:find({ class = "deck-notes-scroll" }).rect.height).below(301)
    reaches_each_application(h, ui)
end)

for _, locale in { "en", "sk" } do
    test("the level foot fits the faceplate in " .. locale, function(h)
        local ui = h.mount({
            width = 1366,
            output = { width = 1366, height = 768 },
            settings = { shell = { i18n = { locale = locale } } },
            services = { ["mesh.audio"] = { percent = 100, muted = false } },
        })
        h.advance(600)
        local plate = ui:find({ class = "deck-plate" }).rect
        for _, rocker in ui:all({ class = "deck-rocker" }) do
            h.expect(rocker.rect.x + rocker.rect.width <= plate.x + plate.width).truthy()
        end
    end)
end

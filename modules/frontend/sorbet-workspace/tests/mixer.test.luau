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

local function bubbles(h, count)
    local ui = h.mount({
        props = { view = "bubbles" },
        services = { ["mesh.audio"] = { percent = 40, muted = false }, [DEVICES] = playing(count) },
    })
    h.advance(1500)
    return ui
end

local function open_mixer(h, ui)
    ui:find({ class = "sorbet-b-volume" }):hover()
    h.advance(1500)
    ui:find({ role = "button", name = "App volumes" }):tap()
    h.advance(800)
end

test("the volume bubble opens a card with each application's volume and mute", function(h)
    local ui = bubbles(h)
    h.expect(ui:query({ role = "slider", name = "Volume of Firefox" })).missing()
    open_mixer(h, ui)
    h.expect(ui:popups()).count(1)
    reaches_each_application(h, ui)
end)

test("the swollen volume bubble holds its slider and the card button", function(h)
    local ui = bubbles(h)
    ui:find({ class = "sorbet-b-volume" }):hover()
    h.advance(1500)
    local bubble = ui:find({ class = "sorbet-b-volume" }).rect
    local button = ui:find({ role = "button", name = "App volumes" }).rect
    h.expect(button.x + button.width <= bubble.x + bubble.width).truthy()
    h.expect(ui:find({ role = "slider", name = "Volume" }).rect.width).above(90)
end)

test("the card stays in place with many applications", function(h)
    local ui = bubbles(h, 14)
    open_mixer(h, ui)
    h.expect(ui:find({ class = "sorbet-mixer" }).rect.height).below(321)
end)

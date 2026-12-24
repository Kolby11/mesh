local test = require("mesh.test")

local DEVICES = "mesh.audio-devices"

local function playing(h)
    local ui = h.mount({
        props = { view = "shade" },
        services = {
            ["mesh.audio"] = { percent = 40, muted = false },
            [DEVICES] = {
                available = true,
                sinks = { { id = 40, name = "Speakers", default = true, volume = 40, muted = false } },
                sources = {},
                streams = {
                    { id = 70, name = "Firefox", default = false, volume = 30, muted = false },
                    { id = 71, name = "Spotify", default = false, volume = 80, muted = true },
                },
            },
        },
    })
    ui:find({ role = "button", name = "Per-application volume" }):click()
    return ui
end

test("the shade mixer lists each playing application with its level and mute state", function(h)
    local ui = playing(h)
    h.expect(tonumber(ui:find({ role = "slider", name = "Volume of Firefox" }).value)).equals(30)
    h.expect(tonumber(ui:find({ role = "slider", name = "Volume of Spotify" }).value)).equals(80)
    h.expect(ui:find({ role = "button", name = "Mute Firefox" }).pressed).falsy()
    h.expect(ui:find({ role = "button", name = "Unmute Spotify" }).pressed).truthy()
end)

test("the shade mixer's application controls reach that application's stream", function(h)
    local ui = playing(h)
    ui:find({ role = "slider", name = "Volume of Firefox" }):press("ArrowUp")
    ui:find({ role = "button", name = "Unmute Spotify" }):click()
    local calls = ui:calls(DEVICES)
    h.expect(calls).count(2)
    h.expect(calls[1].method).equals("set_volume")
    h.expect(calls[1].args.id).equals(70)
    h.expect(calls[1].args.percent).equals(35)
    h.expect(calls[1].status).equals("completed")
    h.expect(calls[2].method).equals("set_muted")
    h.expect(calls[2].args.id).equals(71)
    h.expect(calls[2].args.muted).equals(false)
    h.expect(calls[2].status).equals("completed")
end)

test("the player keeps its title width on a short screen", function(h)
    local widths = {}
    for index, height in { 1080, 768 } do
        local ui = h.mount({ props = { view = "shade" }, output = { width = 1920, height = height } })
        h.advance(300)
        widths[index] = ui:find({ class = "pocket-player-copy", hidden = true }).rect.width
    end
    h.expect(widths[1]).above(0)
    h.expect(widths[2]).equals(widths[1])
end)

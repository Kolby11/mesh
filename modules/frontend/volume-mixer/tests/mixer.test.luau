local test = require("mesh.test")

local DEVICES = "mesh.audio-devices"

local function devices(overrides)
    local state = {
        available = true,
        sinks = {
            { id = 40, name = "Speakers", default = true, volume = 50, muted = false },
            { id = 41, name = "Headphones", default = false, volume = 60, muted = false },
        },
        sources = {},
        streams = {
            { id = 71, name = "Spotify", default = false, volume = 80, muted = false },
            { id = 70, name = "Firefox", default = false, volume = 30, muted = false },
            { id = 72, name = "Firefox", default = false, volume = 55, muted = true },
        },
    }
    for key, value in overrides or {} do
        state[key] = value
    end
    return { services = { [DEVICES] = state } }
end

test("groups an application's streams and orders them by name", function(h)
    local ui = h.mount(devices())
    local names = ui:all({ class = "app-name" })
    h.expect(names).count(2)
    h.expect(names[1].text).equals("Firefox")
    h.expect(names[2].text).equals("Spotify")
    local slider = ui:find({ role = "slider", name = "Volume of Firefox" })
    h.expect(tonumber(slider.value)).equals(55)
    h.expect(ui:diagnostics()).count(0)
end)

test("a level applies to every stream of the application", function(h)
    local ui = h.mount(devices())
    ui:find({ role = "slider", name = "Volume of Firefox" }):press("ArrowUp")
    local calls = ui:calls(DEVICES)
    h.expect(calls).count(2)
    for index, id in { 70, 72 } do
        h.expect(calls[index].method).equals("set_volume")
        h.expect(calls[index].args.id).equals(id)
        h.expect(calls[index].args.percent).equals(60)
    end
end)

test("muting names the action and reaches the stream", function(h)
    local ui = h.mount(devices())
    ui:find({ role = "button", name = "Mute Spotify" }):click()
    local calls = ui:calls(DEVICES)
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_muted")
    h.expect(calls[1].args.id).equals(71)
    h.expect(calls[1].args.muted).equals(true)
end)

test("choosing an output makes it the default", function(h)
    local ui = h.mount(devices())
    ui:find({ role = "radio", name = "Headphones" }):click()
    local calls = ui:calls(DEVICES)
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_default")
    h.expect(calls[1].args.id).equals(41)
end)

test("silence, one output and a missing provider each say so", function(h)
    local ui = h.mount(devices({ streams = {} }))
    h.expect(ui:text()).contains("Nothing is playing")
    h.service(DEVICES, { sinks = { { id = 40, name = "Speakers", default = true, volume = 50, muted = false } } })
    h.expect(ui:query({ role = "radio" })).missing()
    h.service(DEVICES, { available = false })
    h.expect(ui:text()).contains("Per-application volume needs PipeWire")
end)


test("a stream without a name still has a readable row", function(h)
    local ui = h.mount(devices({ streams = { { id = 70, name = "", default = false, volume = 30, muted = false } } }))
    h.expect(ui:find({ class = "app-name" }).text).equals("Unknown application")
    ui:find({ role = "button", name = "Mute Unknown application" }):click()
    h.expect(ui:calls(DEVICES)[1].args).equals({ id = 70, muted = true })
end)

test("an application that stops while its level is being set leaves nothing behind", function(h)
    local spotify = { id = 71, name = "Spotify", default = false, volume = 80, muted = false }
    local function firefox(id, volume)
        return { id = id, name = "Firefox", default = false, volume = volume, muted = false }
    end
    local ui = h.mount(devices({ streams = { firefox(70, 30), spotify } }))
    local slider = ui:find({ role = "slider", name = "Volume of Firefox" })
    slider:press("ArrowUp")
    slider:press("ArrowUp")
    h.service(DEVICES, { streams = { spotify } })
    h.advance(400)
    h.expect(ui:query({ role = "slider", name = "Volume of Firefox" })).missing()
    h.expect(ui:calls(DEVICES)).count(1)
    h.service(DEVICES, { streams = { firefox(90, 77), spotify } })
    h.advance(20)
    h.expect(tonumber(ui:find({ role = "slider", name = "Volume of Firefox" }).value)).equals(77)
    h.expect(ui:diagnostics()).count(0)
end)

test("a muted application can be unmuted and keeps its level", function(h)
    local ui = h.mount(devices({ streams = { { id = 71, name = "Spotify", default = false, volume = 80, muted = true } } }))
    h.expect(tonumber(ui:find({ role = "slider", name = "Volume of Spotify" }).value)).equals(80)
    local button = ui:find({ role = "button", name = "Unmute Spotify" })
    h.expect(button.pressed).truthy()
    button:press("Enter")
    h.expect(ui:calls(DEVICES)[1].args).equals({ id = 71, muted = false })
end)

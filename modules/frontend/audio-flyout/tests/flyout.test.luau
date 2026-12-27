local test = require("mesh.test")

local DEVICES = "mesh.audio-devices"

local function devices()
    return {
        available = true,
        sinks = { { id = 1, name = "Speakers", default = true, volume = 38, muted = false } },
        sources = { { id = 2, name = "USB mic", default = true, volume = 64, muted = true } },
        streams = {
            { id = 7, name = "Browser", volume = 17, muted = true },
            { id = 8, name = "Browser", volume = 73, muted = false },
        },
    }
end

test("the flyout groups a browser by its loudest stream without sending commands", function(h)
    local ui = h.mount({ services = { [DEVICES] = devices() } })
    h.expect(ui:popups()).count(0)
    h.expect(ui:all({ class = "section" })).count(3)
    h.expect(ui:all({ class = "node" })).count(3)
    local app = ui:find({ role = "slider", name = "Volume of Browser" })
    h.expect(tonumber(app.value)).equals(73)
    h.expect(ui:calls(DEVICES)).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("flyouts track recording and playback devices without retaining stale rows", function(h)
    local ui = h.mount({
        services = { [DEVICES] = devices() },
        settings = { shell = { i18n = { locale = "sk" } } },
    })
    local mic = ui:find({ role = "button", name = "Zrušiť stlmenie USB mic" })
    h.expect(mic.pressed).equals(true)
    h.service(DEVICES, { available = false })
    h.expect(ui:all({ class = "node" })).count(0)
    h.expect(ui:find({ class = "none" }).text).equals("žiadne zvukové zariadenia")
    local next = devices()
    next.sinks = {}
    next.streams = {}
    h.service(DEVICES, next)
    h.expect(ui:all({ class = "section" })).count(1)
    h.expect(ui:find({ role = "slider" }).name).equals("Hlasitosť USB mic")
    h.expect(ui:popups()).count(0)
    h.expect(ui:calls(DEVICES)).count(0)
end)

test("one mute toggles every stream of the application", function(h)
    local ui = h.mount({ services = { [DEVICES] = devices() } })
    ui:find({ role = "button", name = "Mute Browser" }):click()
    local calls = ui:calls(DEVICES)
    h.expect(calls).count(2)
    h.expect(calls[1].method).equals("set_muted")
    h.expect(calls[1].args).equals({ id = 7, muted = true })
    h.expect(calls[2].args).equals({ id = 8, muted = true })
end)

test("a restarted browser does not inherit a pending level from its old streams", function(h)
    local ui = h.mount({ services = { [DEVICES] = devices() } })
    local browser = { role = "slider", name = "Volume of Browser" }
    ui:find(browser):press("ArrowUp")
    h.expect(tonumber(ui:find(browser).value)).above(73)
    h.expect(ui:calls(DEVICES)).count(2)
    h.service(DEVICES, { streams = {} })
    h.expect(ui:query(browser)).missing()
    h.service(DEVICES, { streams = { { id = 41, name = "Browser", volume = 24, muted = false } } })
    h.expect(tonumber(ui:find(browser).value)).equals(24)
    h.advance(1250)
    h.expect(ui:calls(DEVICES)).count(2)
    h.expect(ui:diagnostics()).count(0)
end)

test("anonymous streams have a readable control name", function(h)
    local state = devices()
    state.streams = { { id = 9, name = "", volume = 17, muted = true } }
    local ui = h.mount({ services = { [DEVICES] = state } })
    ui:find({ role = "button", name = "Unmute Unknown application" }):click()
    h.expect(ui:calls(DEVICES)[1].args).equals({ id = 9, muted = false })
end)

test("a pending drag suppresses a late reading but expires when its streams change", function(h)
    local ui = h.mount({ services = { [DEVICES] = devices() } })
    local browser = { role = "slider", name = "Volume of Browser" }
    ui:find(browser):press("ArrowUp")
    local desired = ui:find(browser).value
    local state = devices()
    state.streams[2].volume = 72
    h.service(DEVICES, state)
    h.expect(ui:find(browser).value).equals(desired)
    h.service(DEVICES, { streams = { { id = 13, name = "Browser", volume = 65, muted = false } } })
    h.expect(tonumber(ui:find(browser).value)).equals(65)
    h.expect(ui:diagnostics()).count(0)
end)

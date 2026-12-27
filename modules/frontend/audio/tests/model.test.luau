local test = require("mesh.test")
local real_require = require
local level = require("@mesh/audio/level")

mesh = { locale = { format_percent = function(value) return tostring(value) .. " %" end } }

local function load_with(name, service)
    require = function(id)
        if id == "mesh.audio@>=1.0" or id == "mesh.audio-devices@>=1.0" then
            assert(service ~= nil, "service unavailable")
            return service
        end
        return real_require(id)
    end
    local ok, model = pcall(real_require, "@mesh/audio/" .. name)
    require = real_require
    assert(ok, model)
    return model
end

test("finite levels clamp before choosing mute, low, medium and high icons", function(h)
    for _, invalid in { false, 0 / 0, math.huge, -math.huge, "bad" } do
        h.expect(level.whole(invalid)).equals(0)
    end
    h.expect(level.whole("49.5")).equals(50)
    h.expect(level.whole(-1)).equals(0)
    h.expect(level.whole(150)).equals(100)
    h.expect(level.whole(200, 150)).equals(150)
    for _, row in { { 0, "muted" }, { 1, "low" }, { 33, "low" }, { 34, "medium" }, { 66, "medium" }, { 67, "high" }, { 150, "high" } } do
        h.expect(level.icon(row[1], false)).equals("audio-volume-" .. row[2])
        h.expect(level.icon(row[1], true)).equals("audio-volume-muted")
    end
end)

test("absent audio services expose no actionable output or streams", function(h)
    local audio = load_with("model")
    local mixer = load_with("mixer")
    h.expect(audio.volume().state).equals("unavailable")
    h.expect(audio.volume().text).equals("")
    h.expect(audio.step(1, 5)).falsy()
    h.expect(audio.toggle_mute()).falsy()
    h.expect(mixer.available()).falsy()
    h.expect(mixer.applications()).count(0)
    h.expect(mixer.outputs()).count(0)
    h.expect(mixer.select_output(42)).falsy()
    h.expect(mixer.route("Browser", 0) == nil).truthy()
end)

test("rapid steps build on the pending level until the service moves or disconnects", function(h)
    local writes = {}
    local service = {
        available = true, percent = 20, muted = false,
        set_volume = function(id, value)
            h.expect(id).equals("default")
            table.insert(writes, value)
        end,
    }
    local audio = load_with("model", service)
    audio.step(1)
    audio.step(1)
    audio.step(-1, 3)
    h.expect(audio.step(0)).falsy()
    h.expect(writes).equals({ 25, 30, 27 })
    service.percent = 40
    audio.nudge(15)
    h.expect(writes[4]).equals(55)
    service.available = false
    h.expect(audio.volume().available).falsy()
    service.available = true
    audio.nudge(5)
    h.expect(writes[5]).equals(45)
end)

test("mute silences the meter without losing the localized level or provider actions", function(h)
    local calls = {}
    local service = {
        available = true, percent = 38.6, muted = true,
        volume_up = function() table.insert(calls, "up") end,
        volume_down = function() table.insert(calls, "down") end,
        toggle_mute = function() table.insert(calls, "toggle") end,
        set_muted = function(id, value) table.insert(calls, { id, value }) end,
    }
    local audio = load_with("model", service)
    local status = audio.volume()
    h.expect(status.text).equals("39 %")
    h.expect(status.level).equals(0)
    h.expect(status.percent).equals(39)
    h.expect(status.state).equals("muted")
    service.muted = false
    h.expect(audio.volume().level).equals(39)
    audio.raise()
    audio.lower()
    audio.toggle_mute()
    audio.set_muted(true)
    h.expect(calls).equals({ "up", "down", "toggle", { "default", true } })
end)

local function devices()
    local calls = {}
    local service = {
        available = true, can_route = true,
        sinks = { { id = 21, name = "Desk", default = true }, { id = 11, name = "Headset" } },
        streams = {
            { id = 7, name = "music", volume = 51, muted = true, playback = true, output_id = 21 },
            { id = 8, name = "Browser", volume = 28, muted = true, playback = true, output_id = 11 },
            { id = 9, name = "Browser", volume = 101.5, muted = false, playback = true, output_id = 21 },
        },
        set_volume = function(id, value) table.insert(calls, { "volume", id, value }) end,
        set_muted = function(id, value) table.insert(calls, { "mute", id, value }) end,
        set_output = function(ids, target)
            table.insert(calls, { "route", ids, target })
            return { id = #calls }
        end,
        set_default = function(id) table.insert(calls, { "default", id }) end,
    }
    return load_with("mixer", service), service, calls
end

test("applications use the loudest stream and mute only when every stream is muted", function(h)
    local mixer, service, calls = devices()
    local apps = mixer.applications()
    h.expect(apps).count(2)
    h.expect(apps[1].key).equals("Browser")
    h.expect(apps[1].ids).equals({ 8, 9 })
    h.expect(apps[1].level).equals(102)
    h.expect(apps[1].muted).falsy()
    h.expect(apps[2].icon).equals("audio-volume-muted")
    mixer.toggle_mute("Browser")
    mixer.set_level("Browser", 200)
    h.expect(calls).equals({ { "mute", 8, true }, { "mute", 9, true }, { "volume", 8, 150 }, { "volume", 9, 150 } })
    service.streams = { service.streams[1] }
    h.expect(mixer.toggle_mute("Browser")).falsy()
    h.expect(mixer.set_level("Browser", 75)).falsy()
    h.expect(calls).count(4)
end)

test("mixed routes follow playback IDs only and a vanished output cannot become default", function(h)
    local mixer, service, calls = devices()
    table.insert(service.streams, { id = 10, name = "Browser", volume = 20 })
    local browser = mixer.applications()[1]
    h.expect(browser.output_id).equals(-1)
    h.expect(browser.playback_ids).equals({ 8, 9 })
    h.expect(mixer.outputs()[1]).equals({ id = 21, name = "Desk", active = true })
    h.expect(mixer.route("Browser", 11).id).equals(1)
    h.expect(mixer.route("Browser", 0).id).equals(2)
    h.expect(mixer.select_output(21)).truthy()
    table.remove(service.sinks)
    h.expect(mixer.route("Browser", 11) == nil).truthy()
    h.expect(mixer.select_output(11)).falsy()
    service.can_route = false
    h.expect(mixer.route("Browser", 21) == nil).truthy()
    h.expect(calls).equals({ { "route", { 8, 9 }, 11 }, { "route", { 8, 9 }, 0 }, { "default", 21 } })
end)

local test = require("mesh.test")

-- A paused track: its position is not extrapolated.
local function track(fields)
    local state = {
        playback_state = "paused",
        player = "spotify",
        title = "Midnight City",
        artist = "M83",
        position = 75,
        length = 200,
    }
    for key, value in fields or {} do
        state[key] = value
    end
    return { services = { ["mesh.media"] = state } }
end

local function toggle(ui)
    return ui:find({ ref = "mediaToggle" })
end

local function glyph(ui)
    return ui:find({ tag = "icon" }).attrs.name
end

test("a paused track shows its title, artist, time and a Play button", function(h)
    local ui = h.mount(track())
    h.expect(ui:text()).equals({ "Midnight City — M83", "1:15 / 3:20" })
    h.expect(toggle(ui).role).equals("button")
    h.expect(toggle(ui).name).equals("Play")
    h.expect(toggle(ui).disabled).equals(false)
    h.expect(glyph(ui)).equals("media-playback-start")
end)

test("a playing track offers Pause", function(h)
    local ui = h.mount(track({ playback_state = "playing", updated_at = os.time() }))
    h.expect(toggle(ui).name).equals("Pause")
    h.expect(glyph(ui)).equals("media-playback-pause")
    h.service("mesh.media", { playback_state = "paused" })
    h.expect(toggle(ui).name).equals("Play")
end)

test("the button toggles playback through the media service", function(h)
    local ui = h.mount(track())
    toggle(ui):click()
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("play_pause")
    h.expect(calls[1].status).equals("completed")
    h.expect(ui:diagnostics()).count(0)
end)

test("without a player, or with nothing loaded, it is idle and inert", function(h)
    local ui = h.mount()
    h.expect(ui:text()).equals({ "Nothing playing" })
    h.expect(toggle(ui).disabled).equals(true)
    toggle(ui):click()
    h.expect(ui:calls()).count(0)
    local empty = h.mount(track({ title = "", artist = "" }))
    h.expect(empty:text()).equals({ "Nothing playing" })
    h.expect(toggle(empty).disabled).equals(true)
end)

test("a track without an artist or a known length shows what it has", function(h)
    local ui = h.mount(track({ artist = "", length = 0, position = 65 }))
    h.expect(ui:text()).equals({ "Midnight City", "1:05" })
end)

test("a position past the end reads as the track's length", function(h)
    local ui = h.mount(track({ position = 250 }))
    h.expect(ui:text()).contains("3:20 / 3:20")
end)

test("a long title stays on one line inside the pill", function(h)
    local ui = h.mount(track())
    local title = ui:find({ class = "media-title" }).rect
    local pill = ui:find({ class = "media-pill" }).rect
    h.service("mesh.media", { title = string.rep("A very long track title ", 6) })
    h.expect(ui:find({ class = "media-title" }).rect.height).equals(title.height)
    h.expect(ui:find({ class = "media-title" }).rect.width).below(261)
    h.expect(ui:find({ class = "media-pill" }).rect.height).equals(pill.height)
end)

test("a playing track's elapsed time runs with the clock", function(h)
    local ui = h.mount(track({ playback_state = "playing", updated_at = h.now() }))
    h.expect(ui:text()).contains("1:15 / 3:20")
    -- The ticker counts from when the widget started it; stop between ticks.
    h.advance(3500)
    h.expect(ui:text()).contains("1:18 / 3:20")
    h.service("mesh.media", { playback_state = "paused", position = 78, updated_at = h.now() })
    h.advance(5000)
    h.expect(ui:text()).contains("1:18 / 3:20")
end)

test("the button dims while no player is running", function(h)
    local ui = h.mount({})
    local idle = toggle(ui)
    h.expect(idle.disabled).truthy()
    h.service("mesh.media", track().services["mesh.media"])
    h.advance(100)
    local live = toggle(ui)
    h.expect(live.disabled).falsy()
    h.expect(idle.opacity).below(live.opacity)
end)

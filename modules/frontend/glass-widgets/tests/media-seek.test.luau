local test = require("mesh.test")

local function open(h, fields)
    local state = {
        available = true, playback_state = "playing", player = "player", title = "Song", artist = "Artist",
        album = "Album", art_path = "", position = 10, length = 300, updated_at = h.now(),
    }
    for key, value in fields or {} do state[key] = value end
    local ui = h.mount({ width = 1920, output = { width = 1920, height = 1080 }, services = { ["mesh.media"] = state } })
    h.advance(800)
    return ui
end

local function slider(ui) return ui:find({ class = "media-seek" }) end
local function shown(ui) return tonumber(slider(ui).value) end

local function seek_forward(h, ui)
    slider(ui):press("PageUp")
    h.advance(50)
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("seek")
    return calls[1].args.position
end

test("a key step sends one seek and holds it over stale samples", function(h)
    local ui = open(h)
    local target = seek_forward(h, ui)
    h.expect(target).above(25)
    -- The player has not applied it yet: a resample continues the old position.
    h.advance(1100)
    h.service("mesh.media", { position = 12, updated_at = h.now() })
    h.advance(1100)
    h.expect(shown(ui)).above(target - 1).below(target + 4)
end)

test("a held seek keeps advancing while the track plays", function(h)
    local ui = open(h)
    local target = seek_forward(h, ui)
    h.advance(3100)
    h.expect(shown(ui)).above(target + 1).below(target + 5)
end)

test("a dragged seek is sent once, on release", function(h)
    local ui = open(h)
    slider(ui):drag_by(60, 0)
    h.advance(50)
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(1)
    local target = calls[1].args.position
    h.expect(shown(ui)).above(target - 1).below(target + 1)
end)

test("a seek the player lands elsewhere shows where it landed", function(h)
    local ui = open(h)
    local target = seek_forward(h, ui)
    h.service("mesh.media", { position = target - 8, updated_at = h.now() })
    h.advance(100)
    h.expect(shown(ui)).above(target - 9).below(target - 6)
end)

test("a paused player that ignores a seek returns to its position", function(h)
    local ui = open(h, { playback_state = "paused" })
    local target = seek_forward(h, ui)
    h.advance(3000)
    h.expect(shown(ui)).equals(target)
    h.advance(3000)
    h.expect(shown(ui)).equals(10)
end)

test("the media card's controls dim while nothing is playing", function(h)
    local ui = open(h, { available = false })
    local idle = {}
    for _, name in { "Previous track", "Play", "Next track" } do
        local control = ui:find({ role = "button", name = name })
        h.expect(control.disabled).truthy()
        idle[name] = control.opacity
    end
    local seek = slider(ui)
    h.expect(seek.disabled).truthy()
    h.service("mesh.media", { available = true, playback_state = "playing", title = "Song", position = 10, length = 300, updated_at = h.now() })
    h.advance(200)
    for name, opacity in idle do
        local control = ui:find({ role = "button", name = if name == "Play" then "Pause" else name })
        h.expect(control.disabled).falsy()
        h.expect(opacity).below(control.opacity)
    end
    h.expect(seek.opacity).below(slider(ui).opacity)
end)

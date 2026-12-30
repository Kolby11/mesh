local test = require("mesh.test")

local function track(h, fields)
    local state = {
        available = true, playback_state = "playing", player = "player", title = "Song", artist = "Artist",
        album = "Album", art_path = "", position = 10, length = 300, updated_at = h.now(),
    }
    for key, value in fields or {} do state[key] = value end
    return state
end

local function open(h, state, settings)
    local sk = settings ~= nil
    local ui = h.mount({ width = 1440, output = { width = 1440, height = 900 }, settings = settings,
        services = { ["mesh.media"] = state or track(h) } })
    h.advance(600)
    ui:find({ name = sk and "Zobraziť všetky panely" or "Show all panels" }):click()
    h.advance(500)
    ui:find({ class = "st-tab", name = sk and "Médiá" or "Media" }):click()
    h.advance(900)
    return ui
end

local function slider(ui)
    return ui:find({ class = "md-seek" })
end

local function shown(ui)
    return tonumber(slider(ui).value)
end

-- A key step commits like the end of a drag. Returns the requested position.
local function seek_forward(h, ui)
    slider(ui):press("PageUp")
    h.advance(50)
    local calls = ui:calls("mesh.media")
    local last = calls[#calls]
    h.expect(last.method).equals("seek")
    h.expect(last.args.position).above(30)
    return last.args.position
end

test("the seek slider follows the playing position", function(h)
    local ui = open(h)
    local start = shown(ui)
    h.expect(start).above(9).below(14)
    h.advance(3000)
    h.expect(shown(ui)).above(start + 2).below(start + 4)
    h.expect(slider(ui).name).equals("Playback position")
    h.expect(ui:diagnostics()).count(0)
end)

test("a seek stays where it was dropped until the player reports it", function(h)
    local ui = open(h)
    local target = seek_forward(h, ui)
    h.expect(shown(ui)).equals(math.floor(target))

    -- The player has not applied the seek yet: the service still extrapolates
    -- the old position, and a resample agrees with it.
    h.advance(1100)
    h.expect(shown(ui)).above(target - 1).below(target + 3)
    h.service("mesh.media", { position = 13, updated_at = h.now() })
    h.advance(1100)
    h.expect(shown(ui)).above(target - 1).below(target + 4)

    h.service("mesh.media", { position = target + 3, updated_at = h.now() })
    h.advance(1100)
    h.expect(shown(ui)).above(target + 2).below(target + 6)
    local value = shown(ui)
    h.expect(ui:all({ class = "md-time" })[1].text).equals(string.format("%d:%02d", value // 60, value % 60))
end)

test("a dragged seek stays where it was released", function(h)
    local ui = open(h)
    slider(ui):drag_by(120, 0)
    h.advance(50)
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("seek")
    local target = calls[1].args.position
    h.expect(target).above(100)
    h.expect(shown(ui)).above(target - 1).below(target + 1)
    h.advance(1100)
    h.expect(shown(ui)).above(target - 1).below(target + 3)
    h.advance(1000)
    h.service("mesh.media", { position = target + 2, updated_at = h.now() })
    h.advance(1100)
    h.expect(shown(ui)).above(target + 1).below(target + 5)
end)

test("a late pre-seek sample cannot undo the landing", function(h)
    local ui = open(h)
    slider(ui):drag_by(100, 0)
    h.advance(50)
    local target = ui:calls("mesh.media")[1].args.position
    h.service("mesh.media", { position = target, updated_at = h.now() })
    h.advance(300)
    h.service("mesh.media", { position = 12, updated_at = h.now() })
    h.advance(100)
    h.expect(shown(ui)).above(target - 1).below(target + 2)
    local seconds = shown(ui)
    h.expect(ui:all({ class = "md-time" })[1].text).equals(string.format("%d:%02d", seconds // 60, seconds % 60))
    h.advance(1100)
    h.expect(shown(ui)).above(target - 1).below(target + 3)
    h.service("mesh.media", { position = target + 2, updated_at = h.now() })
    h.advance(100)
    h.expect(shown(ui)).equals(math.floor(target + 2))
    h.expect(ui:calls("mesh.media")).count(1)
end)

test("a second seek wins over a late reply to the first", function(h)
    local ui = open(h)
    slider(ui):drag_by(110, 0)
    h.advance(100)
    slider(ui):drag_by(-60, 0)
    h.advance(100)
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(2)
    local first, last = calls[1].args.position, calls[2].args.position
    h.expect(last).below(first - 20)
    h.service("mesh.media", { position = first, updated_at = h.now() })
    h.advance(100)
    h.expect(shown(ui)).above(last - 1).below(last + 2)
    h.service("mesh.media", { position = last, updated_at = h.now() })
    h.advance(100)
    h.expect(shown(ui)).equals(math.floor(last))
    h.service("mesh.media", { position = first + 1, updated_at = h.now() })
    h.advance(100)
    h.expect(shown(ui)).above(last - 1).below(last + 2)
end)

test("a paused drag settles to the same whole second as its label", function(h)
    local ui = open(h, track(h, { playback_state = "paused" }))
    for index, distance in ipairs({ 110, -60, 75, -32 }) do
        slider(ui):drag_by(distance, 0)
        h.advance(100)
        local target = ui:calls("mesh.media")[index].args.position
        h.service("mesh.media", { position = target, updated_at = h.now() })
        h.advance(250)
        local seconds = math.floor(target)
        h.expect(shown(ui)).equals(seconds)
        h.expect(ui:all({ class = "md-time" })[1].text).equals(string.format("%d:%02d", seconds // 60, seconds % 60))
    end
end)

test("a stale sample cannot rewind a playing seek by one tick", function(h)
    local ui = open(h)
    local target = seek_forward(h, ui)
    h.advance(1100)
    local elapsed = shown(ui)
    h.expect(elapsed).above(target)
    h.service("mesh.media", { position = target, updated_at = h.now() })
    h.advance(100)
    h.expect(shown(ui)).equals(elapsed)
end)

test("a backwards seek rejects the old clock only during settlement", function(h)
    local ui = open(h, track(h, { position = 245 }))
    slider(ui):drag_by(-80, 0)
    h.advance(100)
    local target = ui:calls("mesh.media")[1].args.position
    h.service("mesh.media", { position = target, updated_at = h.now() })
    h.advance(300)
    h.service("mesh.media", { position = 247, updated_at = h.now() })
    h.advance(200)
    h.expect(shown(ui)).above(target - 1).below(target + 2)
    h.advance(5400)
    h.expect(shown(ui)).above(250)
end)

test("a seek the player rounds shows where it landed", function(h)
    local ui = open(h)
    local target = seek_forward(h, ui)
    h.advance(1100)
    h.service("mesh.media", { position = target - 8, updated_at = h.now() })
    h.advance(100)
    h.expect(shown(ui)).above(target - 9).below(target - 6)
end)

test("a seek the player ignores returns to the reported position", function(h)
    local ui = open(h, track(h, { playback_state = "paused" }))
    local target = seek_forward(h, ui)
    h.advance(3000)
    h.expect(shown(ui)).equals(math.floor(target))
    h.advance(3000)
    h.expect(shown(ui)).equals(10)
end)

test("a pending seek does not outlive its track", function(h)
    local ui = open(h)
    seek_forward(h, ui)
    h.service("mesh.media", { title = "Next song", position = 0, length = 200, updated_at = h.now() })
    h.advance(1100)
    h.expect(shown(ui)).below(3)
end)

test("the seek slider is named in Slovak", function(h)
    local ui = open(h, nil, { shell = { i18n = { locale = "sk" } } })
    h.expect(slider(ui).name).equals("Pozícia prehrávania")
end)

test("the transport and the seek slider dim while nothing is playing", function(h)
    local ui = open(h, { available = false })
    local idle = {}
    for _, name in { "Previous track", "Play", "Next track", "Playback position" } do
        local control = ui:find({ name = name })
        h.expect(control.disabled).truthy()
        idle[name] = control.opacity
    end
    h.service("mesh.media", track(h))
    h.advance(200)
    for name, opacity in idle do
        local control = ui:find({ name = if name == "Play" then "Pause" else name })
        h.expect(control.disabled).falsy()
        h.expect(opacity).below(control.opacity)
    end
end)

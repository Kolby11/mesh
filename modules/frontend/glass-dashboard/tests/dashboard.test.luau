local test = require("mesh.test")

local function mount(h, services)
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 }, services = services })
    h.advance(800)
    return ui
end

local function track(h)
    return {
        available = true, playback_state = "playing", player = "player", title = "Song", artist = "Artist",
        album = "Album", art_path = "", position = 10, length = 300, updated_at = h.now(),
    }
end

test("dragging the player's slider seeks once, on release, and stays there", function(h)
    local ui = mount(h, { ["mesh.media"] = track(h) })
    ui:find({ class = "seek" }):drag_by(40, 0)
    h.advance(50)
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("seek")
    local target = calls[1].args.position
    h.advance(1100)
    h.expect(tonumber(ui:find({ class = "seek" }).value)).above(target - 1).below(target + 3)
end)

test("a notification opens only when it has a default action", function(h)
    local function note(id, actions)
        return { id = id, app_name = "Mail", app_icon = "", image = "", summary = "Message " .. id, body = "",
            urgency = 1, actions = actions, time = os.time(), popup = false }
    end
    local ui = mount(h, { ["mesh.notifications"] = { notifications = {
        note(2, { { key = "default", label = "Open" } }), note(1, {}),
    } } })
    local items = ui:all({ class = "item-copy" })
    h.expect({ items[1].disabled, items[2].disabled }).equals({ false, true })
    items[1]:click()
    h.expect(ui:calls("mesh.notifications")[1].args).equals({ id = 2, action = "default" })
end)

test("the dashboard fits a 1366 x 768 output", function(h)
    local ui = mount(h)
    local panel = ui:find({ class = "dashboard" }).rect
    h.expect(panel.x).above(0)
    h.expect(panel.y).above(0)
    h.expect(panel.x + panel.width).below(1366)
    h.expect(panel.y + panel.height).below(768)
    h.expect(ui:diagnostics()).count(0)
end)

test("every meter label fits its tile and keeps its full accessible name", function(h)
    local ui = mount(h)
    local tiles, labels = ui:all({ class = "tile" }), ui:all({ class = "tile-label" })
    h.expect(labels).count(4)
    for index, label in labels do
        local tile = tiles[index].rect
        h.expect(label.rect.x).above(tile.x)
        h.expect(label.rect.x + label.rect.width).below(tile.x + tile.width)
    end
    h.expect(tiles[4].attrs["aria-label"]).contains("Temperature")
end)

local function crowded(h)
    local notes = {}
    for id = 12, 1, -1 do
        notes[#notes + 1] = { id = id, app_name = "Mail", app_icon = "", image = "", summary = "Message " .. id,
            body = "Body", urgency = 1, actions = {}, time = os.time(), popup = false }
    end
    return mount(h, { ["mesh.notifications"] = { notifications = notes } })
end

test("the notification list fills its card and leaves room for the scrollbar", function(h)
    local ui = crowded(h)
    local card, list = ui:find({ class = "notifications" }).rect, ui:find({ class = "list" }).rect
    local item = ui:all({ class = "item" })[1].rect
    h.expect((card.y + card.height) - (list.y + list.height)).below(16)
    -- The bar is 6px wide, 4px in from the list's edge.
    h.expect((list.x + list.width) - (item.x + item.width)).above(10)
end)

test("arrow keys walk the notification list", function(h)
    local ui = crowded(h)
    ui:all({ class = "item-dismiss" })[1]:press("ArrowDown")
    h.advance(200)
    for _ = 1, 7 do
        ui:press("ArrowDown")
        h.advance(200)
    end
    h.expect(ui:all({ class = "item-dismiss" })[9].focused).equals(true)
end)

test("the player's controls dim while nothing is playing", function(h)
    local ui = mount(h, {})
    local idle = {}
    for _, name in { "Previous track", "Play", "Next track", "Seek" } do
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

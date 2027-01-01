local test = require("mesh.test")

local LONG = "A very long title that keeps going, Symphony No. 9 in D minor, Op. 125 (Remastered 2011 Deluxe Edition)"

local function now(h)
    return math.floor(h.now())
end

local function open(h, tab, options)
    options = options or {}
    options.output = options.output or { width = 1366, height = 768 }
    options.width = options.output.width
    options.theme = "@themes/onyx"
    local ui = h.mount(options)
    h.advance(600)
    ui:all({ class = "st-glyph-button" })[1]:click()
    h.advance(500)
    ui:find({ class = "st-tab", name = tab }):click()
    h.advance(900)
    return ui
end

local function right(rect) return rect.x + rect.width end
local function bottom(rect) return rect.y + rect.height end

local function expect_inside(h, element, box)
    h.expect(element.rect.x).above(box.x - 1)
    h.expect(right(element.rect)).below(right(box) + 1)
    h.expect(bottom(element.rect)).below(bottom(box) + 1)
end

test("a long track title leaves the Home tiles their size", function(h)
    local ui = open(h, "Home", { services = {
        ["mesh.media"] = { available = true, playback_state = "paused", player = "p", title = LONG, artist = LONG,
            length = 100, position = 1, updated_at = now(h) },
        ["mesh.weather"] = { available = true, location = LONG, temperature = 3, weather_code = 61, updated_at = now(h) },
    } })
    local tiles = ui:all({ class = "hm-tile" })
    h.expect(tiles).count(4)
    h.expect(bottom(ui:find({ class = "hm-action" }).rect)).below(bottom(ui:find({ class = "island" }).rect) - 12)
    local island = ui:find({ class = "island" }).rect
    for _, tile in tiles do
        h.expect(math.abs(tile.rect.width - tiles[1].rect.width)).below(2)
        expect_inside(h, tile, island)
    end
    h.expect(ui:diagnostics()).count(0)
end)

test("a notification keeps its time, dismiss button and actions inside the card", function(h)
    local ui = open(h, "Notifications", { services = { ["mesh.notifications"] = { available = true, notifications = { {
        id = 1, app_name = LONG, summary = LONG, body = LONG, time = now(h) - 90000, urgency = 1, actions = {
            { key = "a", label = "Open the conversation in the browser" },
            { key = "b", label = "Mark as read and archive" },
            { key = "c", label = "Remind me again tomorrow morning" },
            { key = "d", label = LONG },
        },
    } } } } })
    local card = ui:find({ class = "nt-card" }).rect
    expect_inside(h, ui:find({ class = "nt-card-close" }), card)
    h.expect(ui:find({ class = "nt-card-close" }).rect.width).equals(24)
    local actions = ui:all({ class = "nt-card-action" })
    h.expect(actions).count(4)
    for _, action in actions do expect_inside(h, action, card) end
end)

test("ages count on while a panel is open and older entries show their date", function(h)
    local ui = open(h, "Clipboard", { services = { ["mesh.clipboard"] = { available = true, paused = false, entries = {
        { id = "2", text = "new", time = now(h), truncated = false },
        { id = "1", text = "old", time = now(h) - 3 * 86400, truncated = false },
    } } } })
    local ages = ui:all({ class = "cb-entry-meta" })
    h.expect(ages[1].text).equals("now")
    h.expect(ages[2].text).equals(os.date("%b ", now(h) - 3 * 86400) .. tonumber(os.date("%d", now(h) - 3 * 86400)))
    h.advance(120000)
    h.expect(ui:all({ class = "cb-entry-meta" })[1].text).contains("min ago")
end)

test("Controls tiles hold long names, also in Slovak", function(h)
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 }, theme = "@themes/onyx",
        settings = { shell = { i18n = { locale = "sk" } } },
        services = { ["mesh.network"] = { available = true, wifi_enabled = true, connected = true, kind = "wifi", ssid = LONG } } })
    h.advance(600)
    ui:find({ name = "Zobraziť všetky panely" }):click()
    h.advance(500)
    ui:find({ class = "st-tab", name = "Ovládanie" }):click()
    h.advance(900)
    local tiles = ui:all({ class = "ct-tile" })
    local labels, states = ui:all({ class = "ct-tile-label" }), ui:all({ class = "ct-tile-state" })
    h.expect(tiles).count(8)
    for index, tile in tiles do
        expect_inside(h, labels[index], tile.rect)
        expect_inside(h, states[index], tile.rect)
        h.expect(bottom(labels[index].rect)).below(states[index].rect.y + 1)
    end
    h.expect(labels[7].text).equals("Režim napájania")
    h.expect(labels[7].rect.height).above(labels[1].rect.height + 8)
end)

test("the calendar's weekday names stand over their columns", function(h)
    local ui = open(h, "Calendar")
    local names, days = ui:all({ class = "cl-weekday", hidden = true }), ui:all({ class = "cl-day" })
    h.expect(names).count(7)
    for index, name in names do
        local centre = name.rect.x + name.rect.width / 2
        h.expect(math.abs(centre - (days[index].rect.x + days[index].rect.width / 2))).below(2)
    end
end)

test("the search field's focus ring fits the closed search panel", function(h)
    local ui = open(h, "Search")
    local field, island = ui:find({ ref = "islandSearch" }), ui:find({ class = "island" }).rect
    h.expect(field.focused).equals(true)
    h.expect(bottom(field.rect)).below(bottom(island) - 8)
    h.expect(field.rect.height).above(24)
end)

test("the last recording's path stays inside the panel", function(h)
    local ui = open(h, "Recording", { services = { ["mesh.recorder"] = {
        available = true, recording = false, started_at = 0, output = "/home/someone/Videos/" .. string.rep("long-name-", 20) .. ".mp4",
    } } })
    expect_inside(h, ui:find({ class = "cp-output" }), ui:find({ class = "island" }).rect)
end)

test("calendar paging keeps the chosen first weekday and marks the local date", function(h)
    local ui = open(h, "Calendar", { settings = { shell = { i18n = { first_day = "saturday" } } } })
    local function first() return ui:all({ class = "cl-weekday", hidden = true })[1].attrs.content end
    h.expect(first()).equals("Sat")
    h.expect(ui:find({ class = "cl-day-today" }).text).equals(tostring(os.date("*t", h.now()).day))
    ui:all({ class = "cl-nav-button" })[1]:click()
    h.advance(350)
    h.expect(first()).equals("Sat")
    h.expect(ui:query({ class = "cl-day-today" })).missing()
    ui:find({ class = "cl-nav-today" }):click()
    h.advance(350)
    h.expect(ui:all({ class = "cl-day-today" })).count(1)
    h.expect(ui:diagnostics()).count(0)
end)

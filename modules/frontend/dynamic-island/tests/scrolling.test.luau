local test = require("mesh.test")

local SIZE = { width = 1440, height = 900 }
-- Ten wheel notches.
local TURN = 150

local function clips(h, count)
    local entries = {}
    for index = 1, count do
        entries[index] = { id = tostring(index), text = "copy " .. index, time = h.now() - index, truncated = false }
    end
    return { ["mesh.clipboard"] = { available = true, paused = false, entries = entries } }
end

-- A list's scroll offset is not part of an element's rectangle, so the tests
-- read it from what a press at a fixed point reaches.
local function copied_at(h, ui, x, y)
    ui:tap(x, y)
    h.advance(50)
    local calls = ui:calls("mesh.clipboard")
    h.expect(calls[#calls].method).equals("copy")
    return tonumber(calls[#calls].args.id)
end

test("the wheel scrolls a list in an open island", function(h)
    local ui = h.mount({ width = SIZE.width, output = SIZE, services = clips(h, 30) })
    h.advance(600)
    ui:find({ name = "Show all panels" }):click()
    h.advance(500)
    ui:find({ class = "st-tab", name = "Clipboard" }):click()
    h.advance(900)
    local first = ui:all({ class = "cb-entry" })[1].rect
    local x, y = first.x + 40, first.y + first.height / 2
    h.expect(copied_at(h, ui, x, y)).equals(1)

    ui:wheel(x, y, -TURN)
    h.advance(400)
    h.expect(copied_at(h, ui, x, y)).above(3)

    ui:wheel(x, y, TURN * 2)
    h.advance(400)
    h.expect(copied_at(h, ui, x, y)).equals(1)
    h.expect(ui:diagnostics()).count(0)
end)

local function selected_page(ui)
    for _, tab in ui:all({ role = "tab" }) do
        if tab.selected then return tab.name end
    end
    return ""
end

test("the wheel scrolls Settings inside the island", function(h)
    local ui = h.mount({ width = SIZE.width, output = SIZE })
    h.advance(600)
    ui:find({ class = "st-status" }):click()
    h.advance(700)
    ui:find({ class = "hm-action" }):click()
    h.advance(900)
    local first = ui:all({ role = "tab" })[1]
    local x, y = first.rect.x + first.rect.width / 2, first.rect.y + first.rect.height / 2
    ui:tap(x, y)
    h.advance(300)
    h.expect(selected_page(ui)).equals(first.name)

    ui:wheel(x, y, -TURN)
    h.advance(400)
    ui:tap(x, y)
    h.advance(300)
    h.expect(selected_page(ui)).differs(first.name)
end)

test("the clock scrolls to the Start button on a short display", function(h)
    local reserved = { top = 40, bottom = 180 }
    local ui = h.mount({
        output = { width = 1366, height = 600 },
        safe_area = reserved,
    })
    h.advance(600)
    ui:find({ name = "Show all panels" }):click()
    h.advance(500)
    ui:find({ class = "st-tab", name = "Clock" }):click()
    h.advance(900)
    local body = ui:find({ class = "is-body-short" }).rect
    local start = ui:find({ class = "ck-action-main", name = "Start" }).rect
    local bottom = body.y + body.height
    h.expect(bottom <= 600 - reserved.top - reserved.bottom).truthy()
    h.expect(start.y).above(bottom)
    local x = start.x + start.width / 2
    ui:wheel(x, body.y + body.height / 2, -2 * TURN)
    h.advance(500)
    ui:tap(x, bottom - start.height / 2)
    h.advance(100)
    h.expect(ui:find({ class = "ck-action-main" }).name).equals("Pause")
    h.expect(ui:diagnostics()).count(0)
end)

test("the wheel still switches faces on the compact island", function(h)
    local ui = h.mount({ width = SIZE.width, output = SIZE })
    h.advance(600)
    h.expect(ui:all({ class = "mf-media-face" })).count(0)
    ui:find({ class = "st-status" }):wheel(1)
    h.advance(700)
    h.expect(ui:all({ class = "mf-media-face" })).count(1)
    h.expect(ui:all({ class = "st-status" })).count(0)
    h.expect(ui:all({ class = "is-nav" })).count(0)
end)

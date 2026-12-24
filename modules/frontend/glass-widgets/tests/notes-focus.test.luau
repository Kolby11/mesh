local test = require("mesh.test")

local function focused(ui)
    local found = {}
    for _, el in ui:all({}) do
        if el.focused then found[#found + 1] = el.role .. ":" .. (el.classes[1] or "") end
    end
    return found
end

test("the board starts with focus on its edit button and no notes field", function(h)
    local ui = h.mount()
    h.expect(#ui:all({ role = "text-input" })).equals(0)
    h.expect(focused(ui)).equals({ "button:widget-edit" })
end)

test("a notes field added from the library is not focused until the user clicks it", function(h)
    local ui = h.mount()
    ui:all({ class = "widget-edit" })[1]:click()
    h.advance(300)
    ui:find({ name = "Add Notes" }):click()
    ui:find({ class = "library-done" }):click()
    h.advance(300)
    local input = ui:find({ role = "text-input" })
    h.expect(input.focused).equals(false)
    input:tap()
    h.expect(ui:find({ role = "text-input" }).focused).equals(true)
end)

test("notes and the library follow every change to the board", function(h)
    local ui = h.mount()
    h.advance(600)
    ui:all({ class = "widget-edit" })[1]:click()
    h.advance(300)
    ui:find({ name = "Add Notes" }):click()
    h.expect(ui:find({ class = "notes-empty" }).visible).equals(true)
    h.expect(ui:find({ name = "Now playing is already on the desktop" }).disabled).equals(true)
    ui:find({ name = "Remove Now playing" }):click()
    h.advance(100)
    h.expect(ui:query({ class = "media-card" })).missing()
    h.expect(ui:find({ name = "Add Now playing" }).disabled).equals(false)
    ui:find({ class = "library-done" }):click()
    h.advance(300)

    for _, text in { "Milk", "Bread" } do
        ui:find({ role = "text-input" }):type(text)
        ui:find({ class = "notes-add" }):click()
        h.advance(50)
    end
    local texts = {}
    for _, el in ui:all({ class = "notes-text" }) do texts[#texts + 1] = el.text end
    h.expect(texts).equals({ "Bread", "Milk" })
    ui:find({ name = "Delete note: Bread" }):click()
    h.advance(50)
    h.expect(ui:all({ class = "notes-text" })).count(1)
    h.expect(ui:query({ class = "notes-empty" })).missing()
    h.expect(ui:diagnostics()).count(0)
end)

test("moving a widget by key moves only that widget", function(h)
    local ui = h.mount()
    h.advance(600)
    ui:all({ class = "widget-edit" })[1]:click()
    h.advance(300)
    ui:find({ name = "Add Clock" }):click()
    h.advance(600)
    -- `rect` ignores the translate that places default widgets, so this moves
    -- one that has a position of its own.
    local clock, weather = ui:find({ class = "clock-card" }).rect, ui:find({ class = "weather-card" }).rect
    ui:all({ class = "edit-grip" })[3]:press("ArrowDown")
    h.advance(50)
    h.expect(ui:find({ class = "clock-card" }).rect.y).equals(clock.y + 10)
    h.expect(ui:find({ class = "weather-card" }).rect).equals(weather)
end)

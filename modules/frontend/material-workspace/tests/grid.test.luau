local test = require("mesh.test")

local PITCH = 156

local function mount(h, options)
    options = options or {}
    options.theme = "@mesh/material"
    local ui = h.mount(options)
    h.advance(400)
    return ui
end

local function edit(h, ui)
    ui:find({ class = "tool-edit" }):click()
    h.advance(400)
end

local function ids(ui)
    local found = {}
    for _, el in ui:all({ class = "widget" }) do found[#found + 1] = el.ref end
    return found
end

local function cell(ui, id)
    local origin = ui:find({ class = "widget-grid" }).rect
    local rect = ui:find({ ref = id }).rect
    return { math.floor((rect.x - origin.x) / PITCH + 0.5), math.floor((rect.y - origin.y) / PITCH + 0.5) }
end

test("the toolbar enters and leaves edit mode", function(h)
    local ui = mount(h)
    h.expect(ui:query({ class = "tool-done" })).missing()
    h.expect(#ui:all({ class = "drag-handle" })).equals(0)
    edit(h, ui)
    h.expect(ui:query({ class = "tool-edit" })).missing()
    h.expect(ui:find({ class = "tool-add" }).name).equals("Add widget")
    h.expect(ui:find({ class = "tool-reset" }).name).equals("Reset layout")
    h.expect(#ui:all({ class = "drag-handle" })).equals(4)
    h.expect(ui:find({ name = "Move Clock" }).role).equals("button")
    ui:find({ class = "tool-done" }):click()
    h.advance(400)
    h.expect(#ui:all({ class = "drag-handle" })).equals(0)
end)

test("widgets sit on grid cells without overlapping", function(h)
    local ui = mount(h)
    h.expect(ids(ui)).equals({ "clock-1", "system-1", "weather-1", "media-1" })
    h.expect(cell(ui, "clock-1")).equals({ 0, 0 })
    h.expect(cell(ui, "system-1")).equals({ 2, 0 })
    h.expect(cell(ui, "weather-1")).equals({ 4, 0 })
    h.expect(cell(ui, "media-1")).equals({ 0, 2 })
    h.expect(ui:find({ ref = "clock-1" }).rect.width).equals(296)
    h.expect(ui:find({ ref = "media-1" }).rect.width).equals(452)
end)

test("the picker adds a widget to the first free cell", function(h)
    local ui = mount(h)
    edit(h, ui)
    h.expect(ui:query({ role = "dialog" })).missing()
    ui:find({ class = "tool-add" }):click()
    h.advance(400)
    h.expect(ui:find({ role = "dialog" }).attrs["aria-label"]).equals("Widgets")
    h.expect(ui:text()).contains("Time and date")
    ui:find({ name = "Add Clock" }):click()
    h.advance(400)
    h.expect(ids(ui)).contains("clock-2")
    h.expect(cell(ui, "clock-2")).equals({ 6, 0 })
    h.expect(ui:find({ role = "status" }).text).equals("Clock added at column 7, row 1")
    h.expect(ui:text()).contains("2 on desktop")
end)

test("arrow keys move a focused widget and others make room", function(h)
    local ui = mount(h)
    edit(h, ui)
    local handle = ui:find({ name = "Move Weather" })
    handle:press("ArrowRight")
    h.advance(400)
    h.expect(cell(ui, "weather-1")).equals({ 5, 0 })
    ui:find({ name = "Move Weather" }):press("ArrowDown")
    h.advance(400)
    h.expect(cell(ui, "weather-1")).equals({ 5, 1 })
    h.expect(ui:find({ role = "status" }).text).equals("Weather moved to column 6, row 2")
    ui:find({ name = "Move Clock" }):press("ArrowLeft")
    h.advance(400)
    h.expect(cell(ui, "clock-1")).equals({ 0, 0 })
    ui:find({ name = "Move Clock" }):press("ArrowRight")
    h.advance(400)
    h.expect(cell(ui, "clock-1")).equals({ 1, 0 })
    h.expect(cell(ui, "system-1")).equals({ 3, 0 })
end)

test("dragging a handle snaps the widget to the nearest cell", function(h)
    local ui = mount(h)
    edit(h, ui)
    ui:find({ name = "Move Weather" }):drag_by(PITCH + 30, 2 * PITCH - 40)
    h.advance(400)
    h.expect(cell(ui, "weather-1")).equals({ 5, 2 })
    h.expect(ui:query({ class = "drop-target" })).missing()
    ui:find({ name = "Move Weather" }):drag_by(4, 3)
    h.advance(400)
    h.expect(cell(ui, "weather-1")).equals({ 5, 2 })
end)

test("Delete and the remove button remove a widget, reset restores the default", function(h)
    local ui = mount(h)
    edit(h, ui)
    ui:find({ name = "Move System" }):press("Delete")
    h.advance(400)
    h.expect(ids(ui)).equals({ "clock-1", "weather-1", "media-1" })
    h.expect(ui:find({ role = "status" }).text).equals("System removed")
    ui:find({ name = "Remove Clock" }):click()
    h.advance(400)
    h.expect(ids(ui)).equals({ "weather-1", "media-1" })
    ui:find({ class = "tool-reset" }):click()
    h.advance(400)
    h.expect(ids(ui)).equals({ "clock-1", "system-1", "weather-1", "media-1" })
end)

test("Escape closes the picker, then leaves edit mode", function(h)
    local ui = mount(h)
    edit(h, ui)
    ui:find({ class = "tool-add" }):click()
    h.advance(400)
    ui:find({ name = "Move Clock" }):press("Escape")
    h.advance(400)
    h.expect(ui:query({ role = "dialog" })).missing()
    h.expect(#ui:all({ class = "drag-handle" })).equals(4)
    ui:find({ name = "Move Clock" }):press("Escape")
    h.advance(400)
    h.expect(#ui:all({ class = "drag-handle" })).equals(0)
end)

test("a stored layout is restored as saved and bad records are dropped", function(h)
    local grid = require("@mesh/material-workspace/grid")
    local layout = grid.add(grid.defaults(), "weather", 8)
    layout = grid.place(layout, "weather-2", 5, 4, 8)
    layout = grid.remove(layout, "system-1")
    h.expect(grid.restore(layout)).equals(layout)
    h.expect(grid.arrange(grid.restore(layout), 8)).equals(layout)
    h.expect(grid.restore(nil)).equals(grid.defaults())
    local cleaned = grid.restore({
        "junk",
        { id = "clock-1", kind = "clock", col = 1, row = 0 / 0, w = 99 },
        { id = "clock-1", kind = "clock", col = 3, row = 0 },
        { id = "x", kind = "unknown" },
    })
    h.expect(#cleaned).equals(1)
    h.expect(cleaned[1].w).equals(4)
    local placed = grid.arrange(cleaned, 8)
    h.expect({ placed[1].col, placed[1].row }).equals({ 0, 0 })
end)

test("a narrower grid reflows widgets without overlap", function(h)
    local grid = require("@mesh/material-workspace/grid")
    local narrow = grid.arrange(grid.defaults(), 4)
    local cells = {}
    for _, widget in narrow do
        h.expect(widget.col + widget.w <= 4).truthy()
        for col = widget.col, widget.col + widget.w - 1 do
            for row = widget.row, widget.row + widget.h - 1 do
                local key = col .. ":" .. row
                h.expect(cells[key]).equals(nil)
                cells[key] = true
            end
        end
    end
end)

test("the desktop lays its widgets out for the output it opens on", function(h)
    for _, size in { { 640, 800 }, { 1366, 768 } } do
        local ui = mount(h, { width = size[1], output = { width = size[1], height = size[2] }, safe_area = { top = 0, right = 0, bottom = 0, left = 0 } })
        local grid_rect = ui:find({ class = "widget-grid" }).rect
        for _, id in ids(ui) do
            local rect = ui:find({ ref = id }).rect
            h.expect(rect.x + rect.width <= grid_rect.x + grid_rect.width).equals(true)
            h.expect(rect.y + rect.height <= grid_rect.y + grid_rect.height).equals(true)
        end
    end
end)

test("Slovak names the editing controls", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { locale = "sk" } } } })
    edit(h, ui)
    h.expect(ui:find({ class = "tool-add" }).name).equals("Pridať widget")
    h.expect(ui:find({ name = "Presunúť widget Hodiny" }).role).equals("button")
end)

test("the imported dock controls mount without diagnostics", function(h)
    local ui = mount(h)
    h.expect(ui:diagnostics()).equals({})
end)

local function open_picker(h, ui)
    ui:find({ class = "tool-add" }):click()
    h.advance(400)
end

local function status(ui)
    return ui:find({ role = "status" }).text
end

local LAPTOP = { width = 1366, output = { width = 1366, height = 768 } }

test("editing one widget with the picker open leaves the others where they were", function(h)
    local ui = mount(h, LAPTOP)
    edit(h, ui)
    ui:find({ name = "Move Weather" }):press("ArrowRight")
    h.advance(400)
    open_picker(h, ui)
    h.expect(cell(ui, "weather-1")).equals({ 5, 0 })
    ui:find({ name = "Move Clock" }):press("ArrowDown")
    h.advance(400)
    ui:find({ class = "picker-close" }):click()
    h.advance(400)
    h.expect(cell(ui, "clock-1")).equals({ 0, 1 })
    h.expect(cell(ui, "system-1")).equals({ 2, 0 })
    h.expect(cell(ui, "weather-1")).equals({ 5, 0 })
end)

test("a drag follows the pointer on the grid the open picker shrinks", function(h)
    local ui = mount(h, LAPTOP)
    edit(h, ui)
    ui:find({ name = "Remove System" }):click()
    open_picker(h, ui)
    -- One column is 156 pixels at full size and about 114 beside the picker.
    ui:find({ name = "Move Clock" }):drag_by(228, 0)
    h.advance(400)
    h.expect(cell(ui, "clock-1")).equals({ 2, 0 })
end)

test("an edit on a narrow output keeps the cells of the wide layout", function(h)
    local grid = require("@mesh/material-workspace/grid")
    local wide = grid.defaults()
    wide = grid.place(wide, "weather-1", 8, 1, 11)
    wide = grid.place(wide, "media-1", 7, 5, 11)
    local edited = grid.move(wide, "clock-1", 0, 1, 5)
    h.expect(edited[3].col).below(8)
    local stored = grid.adopt(wide, edited, "clock-1", 5)
    h.expect({ stored[1].col, stored[1].row }).equals({ 0, 1 })
    h.expect({ stored[3], stored[4] }).equals({ wide[3], wide[4] })
    h.expect(grid.arrange(stored, 5)).equals(edited)
end)

test("what is stored after an edit draws as the edit did, at any width", function(h)
    local grid = require("@mesh/material-workspace/grid")
    for cols = 2, 9 do
        local list = grid.defaults()
        for step = 1, 40 do
            local id = list[step * 7 % #list + 1].id
            local edited
            if step % 5 == 0 then
                edited = grid.resize(list, id, step % 3 - 1, step % 2, cols)
            elseif step % 11 == 0 then
                edited, id = grid.add(list, "water", cols)
            else
                edited = grid.move(list, id, step % 3 - 1, step % 4 - 1, cols)
            end
            list = grid.adopt(list, edited, id, cols)
            h.expect(grid.arrange(list, cols)).equals(edited)
        end
    end
end)

test("undo and redo step through edits by button and by key", function(h)
    local ui = mount(h)
    edit(h, ui)
    h.expect(ui:find({ class = "tool-undo" }).disabled).equals(true)
    ui:find({ name = "Move Weather" }):press("ArrowRight")
    h.advance(400)
    ui:find({ name = "Remove Clock" }):click()
    h.advance(400)
    h.expect(#ids(ui)).equals(3)
    ui:find({ class = "tool-undo" }):click()
    h.advance(400)
    h.expect(ids(ui)).equals({ "clock-1", "system-1", "weather-1", "media-1" })
    h.expect(status(ui)).equals("Change undone")
    ui:find({ name = "Move Media player" }):press("z", { ctrl = true })
    h.advance(400)
    h.expect(cell(ui, "weather-1")).equals({ 4, 0 })
    h.expect(ui:find({ class = "tool-undo" }).disabled).equals(true)
    ui:find({ name = "Move Media player" }):press("z", { ctrl = true, shift = true })
    h.advance(400)
    h.expect(cell(ui, "weather-1")).equals({ 5, 0 })
    ui:find({ name = "Move Weather" }):press("ArrowRight")
    h.advance(400)
    h.expect(ui:find({ class = "tool-redo" }).disabled).equals(true)
end)

test("the canvas scrolls to the row a keyboard move reaches", function(h)
    local ui = mount(h, LAPTOP)
    edit(h, ui)
    for _ = 1, 4 do
        ui:find({ name = "Move Media player" }):press("ArrowDown")
        h.advance(400)
    end
    h.expect(cell(ui, "media-1")).equals({ 0, 6 })
    -- The widget now ends where the canvas's padding starts, so its remove
    -- button is a widget's height above that.
    local canvas, box = ui:find({ class = "canvas" }).rect, ui:find({ ref = "media-1" }).rect
    ui:tap(box.x + box.width - 34, canvas.y + canvas.height - 24 - box.height + 34)
    h.advance(400)
    h.expect(ids(ui)).lacks("media-1")
end)

test("undo does nothing outside edit mode", function(h)
    local ui = mount(h)
    edit(h, ui)
    ui:find({ name = "Remove Clock" }):click()
    h.advance(400)
    ui:find({ class = "tool-done" }):click()
    h.advance(400)
    ui:find({ class = "tool-edit" }):press("z", { ctrl = true })
    h.advance(400)
    h.expect(#ids(ui)).equals(3)
end)

test("a widget changes height by button, arrow key and corner drag", function(h)
    local ui = mount(h)
    edit(h, ui)
    ui:find({ name = "Make Weather taller" }):click()
    h.advance(400)
    h.expect(ui:find({ ref = "weather-1" }).rect.height).equals(3 * PITCH - 16)
    h.expect(ui:find({ ref = "weather-1" }).rect.width).equals(2 * PITCH - 16)
    h.expect(status(ui)).equals("Weather is now 2 wide and 3 high")
    ui:find({ name = "Resize Weather" }):press("ArrowDown")
    h.advance(400)
    h.expect(ui:find({ ref = "weather-1" }).rect.height).equals(4 * PITCH - 16)
    ui:find({ name = "Resize Weather" }):press("ArrowDown")
    h.advance(400)
    h.expect(ui:find({ ref = "weather-1" }).rect.height).equals(4 * PITCH - 16)
    ui:find({ name = "Resize Weather" }):drag_by(PITCH, -PITCH)
    h.advance(400)
    h.expect(ui:find({ ref = "weather-1" }).rect.height).equals(3 * PITCH - 16)
    h.expect(ui:find({ ref = "weather-1" }).rect.width).equals(3 * PITCH - 16)
    h.expect(cell(ui, "weather-1")).equals({ 4, 0 })
end)

test("a widget is dragged from the picker onto a cell", function(h)
    local ui = mount(h)
    edit(h, ui)
    open_picker(h, ui)
    local from, canvas = ui:find({ name = "Place Clock" }).rect, ui:find({ class = "canvas" }).rect
    local scale = (canvas.width - 48) / ui:find({ class = "widget-grid" }).rect.width
    local x = canvas.x + 24 + (7 * PITCH + 148) * scale
    local y = canvas.y + 24 + (1 * PITCH + 148) * scale
    ui:find({ name = "Place Clock" }):drag_by(x - from.x - from.width / 2, y - from.y - from.height / 2)
    h.advance(400)
    h.expect(cell(ui, "clock-2")).equals({ 7, 1 })
    h.expect(#ids(ui)).equals(5)
    h.expect(ui:query({ class = "drag-ghost" })).missing()
    ui:find({ name = "Place Clock" }):drag_by(0, 60)
    h.advance(400)
    h.expect(#ids(ui)).equals(5)
    ui:find({ name = "Place Clock" }):tap()
    h.advance(400)
    h.expect(#ids(ui)).equals(6)
end)

test("the picker is reached with Tab, and arrow keys and Enter place a widget", function(h)
    local ui = mount(h)
    edit(h, ui)
    open_picker(h, ui)
    -- A drop target is decorative, so only its box tells whether it is shown.
    local function target_width()
        local target = ui:query({ class = "drop-target", hidden = true })
        return target and target.rect.width or 0
    end
    local function press(key)
        ui:press(key)
        h.advance(400)
    end
    ui:find({ name = "Add Clock" }):focus()
    for _ = 1, 20 do
        if ui:find({ name = "Place Storage" }).focused then break end
        press("Tab")
    end
    press("ArrowDown")
    h.expect(status(ui)).equals("Storage: column 7, row 1. Enter places it.")
    h.expect(target_width()).equals(2 * PITCH - 16)
    press("Escape")
    h.expect(target_width()).equals(0)
    h.expect(ui:query({ role = "dialog" })).exists()
    press("ArrowDown")
    press("ArrowRight")
    press("ArrowDown")
    press("Enter")
    h.expect(cell(ui, "storage-1")).equals({ 7, 1 })
    h.expect(target_width()).equals(0)
    press("ArrowDown")
    press("Tab")
    h.expect(target_width()).equals(0)
end)

test("each kind shows its content and mounts without diagnostics", function(h)
    local ui = mount(h, { services = {
        ["mesh.system"] = { disk_used = 60 * 1073741824, disk_total = 100 * 1073741824 },
        ["mesh.weather"] = { temperature = 4, daily = { { time = 1704110400, low = -3, high = 5, condition = "snow" } } },
    } })
    edit(h, ui)
    open_picker(h, ui)
    for _, name in { "Calendar", "Forecast", "Storage", "Water" } do
        ui:find({ name = "Add " .. name }):click()
        h.advance(400)
    end
    h.expect(#ui:all({ class = "day-today", hidden = true })).equals(1)
    h.expect(#ui:all({ class = "week", hidden = true })).equals(7)
    h.expect(ui:text()).contains("60%")
    h.expect(ui:text()).contains("Mon")
    h.expect(ui:find({ ref = "calendar-1" }).rect.height).equals(3 * PITCH - 16)
    h.expect(ui:find({ name = "Remove a glass" }).disabled).equals(true)
    ui:find({ name = "Add a glass" }):click()
    h.advance(400)
    h.expect(ui:text()).contains("1 / 8")
    h.expect(ui:diagnostics()).equals({})
end)

test("layouts saved before heights could change load unchanged", function(h)
    local grid = require("@mesh/material-workspace/grid")
    local old = {
        { id = "clock-1", kind = "clock", col = 3, row = 2, w = 4, h = 2 },
        { id = "media-1", kind = "media", col = 0, row = 0, w = 3, h = 2 },
        { id = "weather-2", kind = "weather", col = 7, row = 5, w = 2, h = 2 },
    }
    h.expect(grid.restore(old)).equals(old)
    h.expect(grid.arrange(grid.restore(old), 11)).equals(old)
    h.expect(grid.restore({ { id = "calendar-1", kind = "calendar", col = 0, row = 0, w = 2, h = 1 } })[1].h).equals(3)
end)

test("a calendar added to the grid uses the saved first weekday", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { first_day = "sunday" } } } })
    edit(h, ui)
    ui:find({ class = "tool-add" }):click()
    h.advance(400)
    ui:find({ name = "Add Calendar" }):click()
    h.advance(400)
    local labels = ui:all({ class = "day-label", hidden = true })
    h.expect(labels[1].attrs.content).equals("Sun")
    h.expect(labels[2].attrs.content).equals("Mon")
    local today = ui:find({ class = "day-today", hidden = true }).rect
    local name = ui:all({ class = "day-name", hidden = true })[os.date("*t", h.now()).wday].rect
    h.expect(math.abs(today.x - name.x)).below(2)
    h.expect(ui:diagnostics()).count(0)
end)

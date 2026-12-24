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

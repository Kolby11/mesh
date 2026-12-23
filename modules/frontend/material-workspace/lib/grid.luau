-- Rules of the desktop widget grid. A layout is a list of
--   { id, kind, col, row, w, h }
-- with zero-based cells and spans in cells. Every function returns a new
-- list, so a view can keep it in a global and in storage.
local grid = {}

grid.CELL = 140
grid.GAP = 16
grid.PITCH = grid.CELL + grid.GAP
grid.MAX_WIDGETS = 24
grid.MAX_ROWS = 48
grid.MIN_SPAN = 2
grid.MAX_SPAN = 4
grid.ORDER = { "clock", "system", "weather", "media" }
grid.KINDS = {
    clock = { icon = "clock", w = 2, h = 2 },
    system = { icon = "utilities-system-monitor", w = 2, h = 2 },
    weather = { icon = "weather-clear", w = 2, h = 2 },
    media = { icon = "media-playback-start", w = 3, h = 2 },
}

local function whole(value, low, high)
    value = tonumber(value)
    if value == nil or value ~= value or value == math.huge or value == -math.huge then return nil end
    return math.clamp(math.floor(value), low, high)
end

function grid.defaults()
    return {
        { id = "clock-1", kind = "clock", col = 0, row = 0, w = 2, h = 2 },
        { id = "system-1", kind = "system", col = 2, row = 0, w = 2, h = 2 },
        { id = "weather-1", kind = "weather", col = 4, row = 0, w = 2, h = 2 },
        { id = "media-1", kind = "media", col = 0, row = 2, w = 3, h = 2 },
    }
end

-- Stored layouts are user data: a malformed record is dropped, and a missing
-- layout means the default one. A record without a cell is placed by
-- `arrange`.
function grid.restore(value)
    if type(value) ~= "table" then return grid.defaults() end
    local list, seen = {}, {}
    for _, record in value do
        if #list >= grid.MAX_WIDGETS then break end
        local spec = type(record) == "table" and grid.KINDS[record.kind] or nil
        if spec and type(record.id) == "string" and #record.id > 0 and #record.id <= 40 and not seen[record.id] then
            seen[record.id] = true
            list[#list + 1] = {
                id = record.id,
                kind = record.kind,
                col = whole(record.col, 0, 255),
                row = whole(record.row, 0, grid.MAX_ROWS - 1),
                w = whole(record.w, grid.MIN_SPAN, grid.MAX_SPAN) or spec.w,
                h = spec.h,
            }
        end
    end
    return list
end

-- Columns that fit in `width` pixels.
function grid.columns(width)
    return math.max(grid.MIN_SPAN, math.floor((width + grid.GAP) / grid.PITCH))
end

function grid.index_of(list, id)
    for index, widget in list do
        if widget.id == id then return index end
    end
    return nil
end

local function free(taken, col, row, w, h)
    for _, other in taken do
        if col < other.col + other.w and other.col < col + w and row < other.row + other.h and other.row < row + h then
            return false
        end
    end
    return true
end

local function first_free(taken, w, h, cols)
    for row = 0, grid.MAX_ROWS * 4 do
        for col = 0, cols - w do
            if free(taken, col, row, w, h) then return col, row end
        end
    end
    return 0, 0
end

-- The layout as drawn in `cols` columns: every widget inside the grid and
-- none overlapping. `active` (an id) keeps its cell; a widget that collides
-- or has no cell takes the first free one, reading rows left to right.
function grid.arrange(list, cols, active)
    local order = {}
    for index, widget in list do
        if widget.id == active then table.insert(order, 1, index) else order[#order + 1] = index end
    end
    local out, taken = table.create(#list), {}
    for _, index in order do
        local widget = table.clone(list[index])
        widget.w = math.min(widget.w, cols)
        local col = widget.col and math.min(widget.col, cols - widget.w) or nil
        local row = widget.row
        if col == nil or row == nil or not free(taken, col, row, widget.w, widget.h) then
            col, row = first_free(taken, widget.w, widget.h, cols)
        end
        widget.col, widget.row = col, row
        taken[#taken + 1] = widget
        out[index] = widget
    end
    return out
end

function grid.rows(list)
    local rows = 0
    for _, widget in list do
        rows = math.max(rows, (widget.row or 0) + widget.h)
    end
    return rows
end

-- Adds a widget of `kind` in the first free cell. Returns the layout and the
-- new widget's id, or the same layout and nil when it cannot be added.
function grid.add(list, kind, cols)
    local spec = grid.KINDS[kind]
    if not spec or #list >= grid.MAX_WIDGETS then return list, nil end
    local serial = 1
    while grid.index_of(list, kind .. "-" .. tostring(serial)) do serial += 1 end
    local out = grid.arrange(list, cols)
    local id = kind .. "-" .. tostring(serial)
    out[#out + 1] = { id = id, kind = kind, w = spec.w, h = spec.h }
    return grid.arrange(out, cols), id
end

function grid.remove(list, id)
    local index = grid.index_of(list, id)
    if not index then return list end
    local out = table.clone(list)
    table.remove(out, index)
    return out
end

-- Puts widget `id` at a cell, clamped to the grid; the widgets it lands on
-- make room. Returns the layout and whether the widget changed cell.
function grid.place(list, id, col, row, cols)
    local out = grid.arrange(list, cols)
    local index = grid.index_of(out, id)
    if not index then return list, false end
    local widget = out[index]
    col = math.clamp(col, 0, cols - widget.w)
    row = math.clamp(row, 0, grid.MAX_ROWS - widget.h)
    if col == widget.col and row == widget.row then return out, false end
    widget.col, widget.row = col, row
    return grid.arrange(out, cols, id), true
end

function grid.move(list, id, dcol, drow, cols)
    local out = grid.arrange(list, cols)
    local index = grid.index_of(out, id)
    if not index then return list, false end
    return grid.place(out, id, out[index].col + dcol, out[index].row + drow, cols)
end

-- Changes the widget's width by `delta` columns.
function grid.resize(list, id, delta, cols)
    local out = grid.arrange(list, cols)
    local index = grid.index_of(out, id)
    if not index then return list, false end
    local widget = out[index]
    local w = math.clamp(widget.w + delta, grid.MIN_SPAN, math.min(grid.MAX_SPAN, cols))
    if w == widget.w then return out, false end
    widget.w = w
    widget.col = math.min(widget.col, cols - w)
    return grid.arrange(out, cols, id), true
end

return grid

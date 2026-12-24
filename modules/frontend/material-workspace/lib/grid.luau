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
grid.MAX_HISTORY = 50
grid.ORDER = { "clock", "calendar", "weather", "forecast", "system", "storage", "media", "water" }
-- `w` and `h` are the size a new widget gets; `min_h` replaces MIN_SPAN for a
-- kind whose content needs more rows.
grid.KINDS = {
    clock = { icon = "clock", w = 2, h = 2 },
    calendar = { icon = "x-office-calendar", w = 2, h = 3, min_h = 3 },
    system = { icon = "utilities-system-monitor", w = 2, h = 2 },
    storage = { icon = "drive-harddisk", w = 2, h = 2 },
    weather = { icon = "weather-clear", w = 2, h = 2 },
    forecast = { icon = "weather-few-clouds", w = 2, h = 2 },
    media = { icon = "media-playback-start", w = 3, h = 2 },
    water = { icon = "water-drop", w = 2, h = 2 },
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
                h = whole(record.h, spec.min_h or grid.MIN_SPAN, grid.MAX_SPAN) or spec.h,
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

local function same(a, b)
    return a.col == b.col and a.row == b.row and a.w == b.w and a.h == b.h
end

-- The layout to keep after an edit of widget `id` made in `cols` columns.
-- `edited` is the arranged result of the edit. Every other widget that did not
-- move, or that a grid too narrow for the layout had already moved, keeps its
-- record from `list`, so cells beyond a narrow grid survive. Drawing the result
-- in `cols` columns gives `edited` again.
function grid.adopt(list, edited, id, cols)
    local before, stored = {}, {}
    for index, widget in grid.arrange(list, cols) do
        before[widget.id], stored[widget.id] = widget, list[index]
    end
    local out, kept = table.create(#edited), 0
    for index, widget in edited do
        local old = before[widget.id]
        if old and (same(old, widget) or widget.id ~= id and not same(old, stored[widget.id])) then
            out[index] = stored[widget.id]
            kept += 1
        else
            out[index] = widget
        end
    end
    while kept > 0 do
        local differs, released = false, false
        for index, widget in grid.arrange(out, cols) do
            if not same(widget, edited[index]) then
                differs = true
                if out[index] ~= edited[index] then
                    out[index] = edited[index]
                    released = true
                    kept -= 1
                end
            end
        end
        if not differs then return out end
        -- Only edited widgets were displaced, so a kept record is in the way.
        if not released then break end
    end
    return edited
end

-- Adds a widget of `kind` at a cell, or in the first free one when `col` and
-- `row` are nil. Returns the layout and the new widget's id, or the same
-- layout and nil when it cannot be added.
function grid.add(list, kind, cols, col, row)
    local spec = grid.KINDS[kind]
    if not spec or #list >= grid.MAX_WIDGETS then return list, nil end
    local serial = 1
    while grid.index_of(list, kind .. "-" .. tostring(serial)) do serial += 1 end
    local out = grid.arrange(list, cols)
    local id = kind .. "-" .. tostring(serial)
    out[#out + 1] = { id = id, kind = kind, col = col, row = row, w = spec.w, h = spec.h }
    return grid.arrange(out, cols, col and id or nil), id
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

-- Changes the widget's size by `dw` columns and `dh` rows, within what its
-- kind allows.
function grid.resize(list, id, dw, dh, cols)
    local out = grid.arrange(list, cols)
    local index = grid.index_of(out, id)
    if not index then return list, false end
    local widget = out[index]
    local w, h = grid.clamp_size(widget.kind, widget.w + dw, widget.h + dh, cols)
    if w == widget.w and h == widget.h then return out, false end
    widget.w, widget.h = w, h
    widget.col = math.min(widget.col, cols - w)
    widget.row = math.min(widget.row, grid.MAX_ROWS - h)
    return grid.arrange(out, cols, id), true
end

function grid.clamp_size(kind, w, h, cols)
    return math.clamp(w, grid.MIN_SPAN, math.min(grid.MAX_SPAN, cols)),
        math.clamp(h, grid.KINDS[kind].min_h or grid.MIN_SPAN, grid.MAX_SPAN)
end

return grid

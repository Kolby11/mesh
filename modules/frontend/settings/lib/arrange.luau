-- Monitor arrangement geometry for the Display page, in logical pixels.
-- A box is { name, x, y, w, h }. Every function is pure: boxes in, positions
-- out, so the drag, keyboard and test paths share one set of rules.
local arrange = {}

-- The shell resolves a disconnected primary to the output at the origin,
-- then to the first live connector. A provider snapshot can lead the shell.
function arrange.primary(outputs, resolved, configured)
    local first, origin, selected
    for _, output in ipairs(outputs or {}) do
        if output.disabled ~= true then
            if (resolved or "") ~= "" and output.name == resolved then return resolved end
            if output.name == configured then selected = output.name end
            first = first or output.name
            local x, y = output.x or 0, output.y or 0
            if x <= 0 and y <= 0 and x + (output.logical_width or 0) > 0 and y + (output.logical_height or 0) > 0 then
                origin = origin or output.name
            end
        end
    end
    return selected or origin or first or ""
end

-- Boxes may share an edge but not area.
local function overlaps(a, b)
    return a.x < b.x + b.w and b.x < a.x + a.w and a.y < b.y + b.h and b.y < a.y + a.h
end

-- A flush placement must share at least this much of the neighbour's edge,
-- so two screens never touch only at a corner.
local MIN_SHARED_EDGE = 100

local function shared_edge(size, other_size)
    return math.max(1, math.min(MIN_SHARED_EDGE, size, other_size))
end

local function others(boxes, name)
    local list = {}
    for _, box in ipairs(boxes) do
        if box.name ~= name then list[#list + 1] = box end
    end
    return list
end

local function find(boxes, name)
    for _, box in ipairs(boxes) do
        if box.name == name then return box end
    end
    return nil
end

local function free(candidate, neighbours)
    for _, other in ipairs(neighbours) do
        if overlaps(candidate, other) then return false end
    end
    return true
end

local function clamp(value, low, high)
    if low > high then return (low + high) / 2 end
    return math.max(low, math.min(high, value))
end

local function distance(ax, ay, bx, by)
    local dx, dy = ax - bx, ay - by
    return math.sqrt(dx * dx + dy * dy)
end

-- Coordinates a box edge may align to along one axis: every other box's
-- start and end, expressed as the moving box's own start.
local function alignments(neighbours, axis, size)
    local list = {}
    for _, other in ipairs(neighbours) do
        local start = axis == "x" and other.x or other.y
        local extent = axis == "x" and other.w or other.h
        list[#list + 1] = start
        list[#list + 1] = start + extent - size
    end
    return list
end

-- The flush placements of `box` against `anchor`: one per side, with the
-- cross-axis coordinate following the proposal, aligned to a neighbour's edge
-- when within `threshold`, and kept touching the anchor.
local function placements(box, anchor, neighbours, x, y, threshold)
    local list = {}
    local function cross(value, size, anchor_start, anchor_size, axis)
        local low = anchor_start - size + shared_edge(size, anchor_size)
        local high = anchor_start + anchor_size - shared_edge(size, anchor_size)
        local best, best_gap = value, threshold + 1
        for _, aligned in ipairs(alignments(neighbours, axis, size)) do
            local gap = math.abs(aligned - value)
            if gap <= threshold and gap < best_gap then best, best_gap = aligned, gap end
        end
        return clamp(best, low, high)
    end
    local vertical = cross(y, box.h, anchor.y, anchor.h, "y")
    local horizontal = cross(x, box.w, anchor.x, anchor.w, "x")
    list[#list + 1] = { x = anchor.x + anchor.w, y = vertical, side = "right" }
    list[#list + 1] = { x = anchor.x - box.w, y = vertical, side = "left" }
    list[#list + 1] = { x = horizontal, y = anchor.y + anchor.h, side = "below" }
    list[#list + 1] = { x = horizontal, y = anchor.y - box.h, side = "above" }
    return list
end

-- Every flush, non-overlapping position `name` could take next to the other
-- boxes, for a proposed top-left of (x, y). Aligned positions (tops, bottoms,
-- lefts, rights) are preferred within `threshold`.
function arrange.candidates(boxes, name, x, y, threshold)
    local box = find(boxes, name)
    if not box then return {} end
    local neighbours = others(boxes, name)
    local list = {}
    for _, anchor in ipairs(neighbours) do
        for _, place in ipairs(placements(box, anchor, neighbours, x, y, threshold or 0)) do
            local candidate = { name = name, x = math.floor(place.x + 0.5), y = math.floor(place.y + 0.5), w = box.w, h = box.h }
            if free(candidate, neighbours) then
                list[#list + 1] = { x = candidate.x, y = candidate.y, side = place.side, anchor = anchor.name }
            end
        end
    end
    return list
end

-- Where a monitor dropped with its top-left at (x, y) comes to rest: the
-- nearest flush position beside another monitor. With no neighbours, or no
-- free flush position, it stays where it was.
function arrange.snap(boxes, name, x, y, threshold)
    local box = find(boxes, name)
    if not box then return nil end
    local best, best_distance
    for _, candidate in ipairs(arrange.candidates(boxes, name, x, y, threshold)) do
        local gap = distance(candidate.x, candidate.y, x, y)
        if not best_distance or gap < best_distance then best, best_distance = candidate, gap end
    end
    if not best then return { x = box.x, y = box.y, side = nil, anchor = nil } end
    return best
end

-- The layout as positions for `set_layout`, with `name` moved to `at`.
function arrange.layout_with(boxes, name, at)
    local positions = {}
    for _, box in ipairs(boxes) do
        if box.name == name then
            positions[#positions + 1] = { name = box.name, x = math.floor(at.x + 0.5), y = math.floor(at.y + 0.5) }
        else
            positions[#positions + 1] = { name = box.name, x = box.x, y = box.y }
        end
    end
    return positions
end

local DIRECTIONS = {
    left = { axis = "x", sign = -1 },
    right = { axis = "x", sign = 1 },
    up = { axis = "y", sign = -1 },
    down = { axis = "y", sign = 1 },
}

-- The next resting position when a monitor is nudged `direction`: the nearest
-- flush position, over all neighbours and alignments, that lies mostly that
-- way from the current one. Nil when there is nowhere further to go.
function arrange.step(boxes, name, direction)
    local rule = DIRECTIONS[direction]
    local box = find(boxes, name)
    if not rule or not box then return nil end
    local neighbours = others(boxes, name)
    local slots = {}
    for _, anchor in ipairs(neighbours) do
        -- Along the shared edge a monitor may line up with either end of its
        -- neighbour, or keep its own offset while it still touches.
        local function offsets(own, size, anchor_start, anchor_size)
            local edge = shared_edge(size, anchor_size)
            return { anchor_start, anchor_start + anchor_size - size, clamp(own, anchor_start - size + edge, anchor_start + anchor_size - edge) }
        end
        local function add(x, y, side)
            local candidate = { name = name, x = x, y = y, w = box.w, h = box.h }
            if free(candidate, neighbours) then slots[#slots + 1] = { x = x, y = y, side = side, anchor = anchor.name } end
        end
        for _, y in ipairs(offsets(box.y, box.h, anchor.y, anchor.h)) do
            add(anchor.x + anchor.w, y, "right")
            add(anchor.x - box.w, y, "left")
        end
        for _, x in ipairs(offsets(box.x, box.w, anchor.x, anchor.w)) do
            add(x, anchor.y + anchor.h, "below")
            add(x, anchor.y - box.h, "above")
        end
    end
    local best, best_score
    for _, slot in ipairs(slots) do
        local along = rule.axis == "x" and (slot.x - box.x) or (slot.y - box.y)
        local across = rule.axis == "x" and (slot.y - box.y) or (slot.x - box.x)
        if along * rule.sign > 0 and math.abs(along) >= math.abs(across) then
            local score = math.abs(along) + math.abs(across) * 2
            if not best_score or score < best_score then best, best_score = slot, score end
        end
    end
    return best
end

-- Bounding box of the boxes, grown by `pad` (a fraction of each dimension) on
-- every side so a monitor can be dragged past the current edge.
function arrange.extent(boxes, pad)
    local left, top, right, bottom = math.huge, math.huge, -math.huge, -math.huge
    for _, box in ipairs(boxes) do
        left, top = math.min(left, box.x), math.min(top, box.y)
        right, bottom = math.max(right, box.x + box.w), math.max(bottom, box.y + box.h)
    end
    if left == math.huge then return { x = 0, y = 0, w = 1, h = 1 } end
    local width, height = right - left, bottom - top
    return { x = left - width * pad, y = top - height * pad, w = width * (1 + 2 * pad), h = height * (1 + 2 * pad) }
end

return arrange

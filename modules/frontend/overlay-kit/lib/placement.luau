local placement = {}
local inward = { top = "bottom", right = "left", bottom = "top", left = "right" }

-- An explicitly placed overlay can have a trigger inside a desktop canvas,
-- away from the surface edge. Only automatic placements follow the edge.
function placement.side(edge, requested, fallback)
    if requested ~= "auto" and requested ~= "auto-end" then return requested end
    local side = inward[edge] or fallback or "bottom"
    return requested == "auto-end" and side .. "-end" or side
end

local function corner(side, cross, vertical)
    return vertical and cross .. "-" .. side or side .. "-" .. cross
end

-- Keep the gap on the opening axis when a horizontal bar becomes a rail.
-- With a centred anchor, grow-start and grow-end move just the gravity.
function placement.popup(edge, gap, align, fallback)
    local side = placement.side(edge, "auto", fallback)
    local vertical = side == "left" or side == "right"
    local start = vertical and "top" or "left"
    local finish = vertical and "bottom" or "right"
    local anchor, gravity = side, side
    if align == "start" or align == "end" then
        anchor = corner(side, align == "start" and start or finish, vertical)
        gravity = corner(side, align == "start" and finish or start, vertical)
    elseif align == "grow-start" or align == "grow-end" then
        gravity = corner(side, align == "grow-start" and start or finish, vertical)
    end
    local offset = (side == "top" or side == "left") and -gap or gap
    return { anchor = anchor, gravity = gravity, x = vertical and offset or 0, y = vertical and 0 or offset }
end

return placement

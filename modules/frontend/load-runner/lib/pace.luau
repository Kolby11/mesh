-- How fast a figure moves for a load in percent. Pure: a view keeps the last
-- pace and passes it back.
local pace = {}

pace.NAMES = { "rest", "walk", "run", "sprint" }

-- Load at which each pace after rest starts, and how far below that a figure
-- has to fall to slow down again: load hovering at an edge must not restart
-- the gait on every sample.
local STARTS = { 10, 35, 70 }
local SLACK = 4

function pace.of(load, previous)
    local value = tonumber(load)
    if value == nil or value ~= value then return "rest" end
    local held = (table.find(pace.NAMES, previous) or 1) - 1
    local level = 0
    for index, start in STARTS do
        if value >= (index <= held and start - SLACK or start) then level = index end
    end
    return pace.NAMES[level + 1]
end

return pace

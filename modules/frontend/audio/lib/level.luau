-- Level rules shared by the output and mixer models. They need no service, so
-- a consumer of one model is not asked for the other's capability.
local level = {}

-- A whole level in 0..`max` (100 by default), rounded to nearest;
-- non-numbers, NaN and infinities read as 0.
function level.whole(value, max)
    local number = tonumber(value)
    if number == nil or number ~= number or number == math.huge or number == -math.huge then
        return 0
    end
    return math.clamp(math.floor(number + 0.5), 0, max or 100)
end

-- The semantic icon for a whole level and mute state.
function level.icon(percent, muted)
    if muted or percent == 0 then
        return "audio-volume-muted"
    elseif percent < 34 then
        return "audio-volume-low"
    elseif percent < 67 then
        return "audio-volume-medium"
    end
    return "audio-volume-high"
end

return level

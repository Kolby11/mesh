-- Presentation model for `mesh.audio`. It is evaluated once per consuming
-- component, with that component's interface declaration and grants, so it
-- holds no state of its own: every function reads the service when called.
-- A view makes a reader reactive by assigning it to a global:
--     vol = computed(audio.volume)
local model = {}

local found, audio = pcall(require, "mesh.audio@>=1.0")
if not found then
    audio = nil
end

local function ready()
    return audio ~= nil and audio.available == true
end

-- A whole level in 0..100, rounded to nearest; non-numbers, NaN and
-- infinities read as 0.
function model.percent(value)
    local number = tonumber(value)
    if number == nil or number ~= number or number == math.huge or number == -math.huge then
        return 0
    end
    return math.clamp(math.floor(number + 0.5), 0, 100)
end

-- The semantic icon for a level and mute state.
function model.icon(percent, muted)
    local level = model.percent(percent)
    if muted or level == 0 then
        return "audio-volume-muted"
    elseif level < 34 then
        return "audio-volume-low"
    elseif level < 67 then
        return "audio-volume-medium"
    end
    return "audio-volume-high"
end

-- The level this consumer last wrote, and the service level it wrote over.
-- Steps arrive faster than a service that has not confirmed the last one, so
-- they build on the written level until the service level moves.
local written, written_over

-- The level a step starts from; forgets the written level once the service
-- has moved.
local function base_level()
    local current = audio.percent
    if written ~= nil and current == written_over then
        return written
    end
    written = nil
    return current
end

-- The default output.
--   available  whether an audio service is serving it
--   percent    whole level, 0..100
--   level      what a meter shows: 0 while muted, otherwise `percent`
--   muted      whether the output is muted
--   state      "unavailable", "muted" or "normal"
--   icon       semantic icon name
--   text       `percent` formatted for the locale; "" when unavailable
function model.volume()
    if not ready() then
        return {
            available = false,
            percent = 0,
            level = 0,
            muted = false,
            state = "unavailable",
            icon = "audio-volume-muted",
            text = "",
        }
    end
    local percent = model.percent(audio.percent)
    base_level()
    local muted = audio.muted == true
    return {
        available = true,
        percent = percent,
        level = muted and 0 or percent,
        muted = muted,
        state = muted and "muted" or "normal",
        icon = model.icon(percent, muted),
        text = mesh.locale.format_percent(percent),
    }
end

-- Actions do nothing while the service is unavailable, and return whether
-- they reached it.

function model.set(percent)
    if not ready() then
        return false
    end
    local level = model.percent(percent)
    written, written_over = level, audio.percent
    audio.set_volume("default", level)
    return true
end

-- Move the level by `delta` percent points.
function model.nudge(delta)
    if not ready() then
        return false
    end
    return model.set(base_level() + (tonumber(delta) or 0))
end

-- One scroll step of `amount` percent points: a positive `dy` raises the
-- level, a negative one lowers it, zero does nothing.
function model.step(dy, amount)
    dy = tonumber(dy) or 0
    if dy == 0 then
        return false
    end
    amount = tonumber(amount) or 5
    return model.nudge(dy > 0 and amount or -amount)
end

-- The provider's own step, as the hardware volume keys take it.
function model.raise()
    if not ready() then
        return false
    end
    audio.volume_up()
    return true
end

function model.lower()
    if not ready() then
        return false
    end
    audio.volume_down()
    return true
end

function model.set_muted(muted)
    if not ready() then
        return false
    end
    audio.set_muted("default", muted == true)
    return true
end

function model.toggle_mute()
    if not ready() then
        return false
    end
    audio.toggle_mute()
    return true
end

return model

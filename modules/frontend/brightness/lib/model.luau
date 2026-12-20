-- Presentation model for `mesh.brightness`. It is evaluated once per consuming
-- component, with that component's interface declaration and grants, so it
-- holds no state of its own: every function reads the service when called.
-- A view makes a reader reactive by assigning it to a global:
--     backlight = computed(brightness.level)
local model = {}

local found, brightness = pcall(require, "mesh.brightness@>=1.0")
if not found then
    brightness = nil
end

local function ready()
    return brightness ~= nil and brightness.available == true
end

local function format_percent(percent)
    if mesh ~= nil and mesh.locale ~= nil and mesh.locale.format_percent ~= nil then
        return mesh.locale.format_percent(percent)
    end
    return string.format("%d%%", percent)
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

-- The semantic icon for a level.
function model.icon(percent)
    local level = model.percent(percent)
    if level == 0 then
        return "display-brightness-off"
    elseif level < 34 then
        return "display-brightness-low"
    elseif level < 67 then
        return "display-brightness-medium"
    end
    return "display-brightness-high"
end

-- The level this consumer last wrote, and the service level it wrote over.
-- Steps arrive faster than a service that has not confirmed the last one, so
-- they build on the written level until the service level moves.
local written, written_over

-- The level a step starts from; forgets the written level once the service
-- has moved.
local function base_level()
    local current = brightness.level
    if written ~= nil and current == written_over then
        return written
    end
    written = nil
    return current
end

-- The display backlight.
--   available  whether a brightness service is serving it
--   percent    whole level, 0..100
--   state      "unavailable" or "normal"
--   icon       semantic icon name; the medium glyph when the level is unknown
--   text       `percent` formatted for the locale; "" when unavailable
function model.level()
    if not ready() then
        return {
            available = false,
            percent = 0,
            state = "unavailable",
            icon = "display-brightness-medium",
            text = "",
        }
    end
    local percent = model.percent(brightness.level)
    base_level()
    return {
        available = true,
        percent = percent,
        state = "normal",
        icon = model.icon(percent),
        text = format_percent(percent),
    }
end

-- Actions do nothing while the service is unavailable, and return whether
-- they reached it.

function model.set(percent)
    if not ready() then
        return false
    end
    local level = model.percent(percent)
    written, written_over = level, brightness.level
    brightness.set(level)
    return true
end

-- Same as `set`, returning the underlying service call handle (or nil when
-- unavailable) for callers that await completion status.
function model.set_async(percent)
    if not ready() then
        return nil
    end
    local level = model.percent(percent)
    written, written_over = level, brightness.level
    return brightness.set(level)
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

return model

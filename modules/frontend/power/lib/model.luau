-- Presentation model for `mesh.power`. It is evaluated once per consuming
-- component, with that component's interface declaration and grants, so it
-- holds no state of its own: every function reads the service when called.
-- A view makes a reader reactive by assigning it to a global:
--     battery = computed(power.battery)
local model = {}

local found, power = pcall(require, "mesh.power@>=1.0")
if not found then
    power = nil
end

-- At or below this level, off the charger, a battery is `low`.
model.LOW_PERCENT = 15
-- At or below this level, off the charger, a battery is `critical`.
model.CRITICAL_PERCENT = 5

-- A whole level in 0..100, rounded to nearest; non-numbers, NaN and
-- infinities read as 0.
function model.percent(value)
    local number = tonumber(value)
    if number == nil or number ~= number or number == math.huge or number == -math.huge then
        return 0
    end
    return math.clamp(math.floor(number + 0.5), 0, 100)
end

-- The semantic icon for a level and charging state.
function model.icon(percent, charging)
    if charging then
        return "battery-full-charging"
    end
    local level = model.percent(percent)
    if level >= 90 then
        return "battery-full"
    elseif level >= 50 then
        return "battery-good"
    elseif level >= 20 then
        return "battery-low"
    end
    return "battery-caution"
end

local function positive(value)
    local number = tonumber(value)
    return number ~= nil and number == number and number > 0 and number ~= math.huge and number or 0
end

local function format_percent(percent)
    if mesh ~= nil and mesh.locale ~= nil and mesh.locale.format_percent ~= nil then
        return mesh.locale.format_percent(percent)
    end
    return string.format("%d%%", percent)
end

-- The battery.
--   available  whether a power service is serving it
--   present    whether the machine has a battery: a service that reports no
--              capacity, no charge and no charging is a desktop on mains
--   percent    whole level, 0..100
--   charging   whether it is on the charger
--   low        at or below LOW_PERCENT and not charging
--   critical   at or below CRITICAL_PERCENT and not charging
--   state      "unavailable", "absent", "charging" or "discharging"
--   icon       semantic icon name; the caution glyph without a battery
--   text       `percent` formatted for the locale; "" without a battery
--   minutes    whole minutes until full while charging, until empty
--              otherwise; 0 when the service has no estimate
--   watts      power draw, 0 when unknown
--   health     capacity against design capacity in percent, 0 when unknown
function model.battery()
    local available = power ~= nil and power.available == true
    local charging = available and power.charging == true
    local present = available and (positive(power.level) > 0 or charging or positive(power.energy_full_watt_hours) > 0)
    if not present then
        return {
            available = available,
            present = false,
            percent = 0,
            charging = false,
            low = false,
            critical = false,
            state = available and "absent" or "unavailable",
            icon = "battery-caution",
            text = "",
            minutes = 0,
            watts = 0,
            health = 0,
        }
    end
    local percent = model.percent(power.level)
    local minutes = charging and power.time_to_full_minutes or power.time_remaining_minutes
    return {
        available = true,
        present = true,
        percent = percent,
        charging = charging,
        low = percent <= model.LOW_PERCENT and not charging,
        critical = percent <= model.CRITICAL_PERCENT and not charging,
        state = charging and "charging" or "discharging",
        icon = model.icon(percent, charging),
        text = format_percent(percent),
        minutes = math.floor(positive(minutes) + 0.5),
        watts = positive(power.power_draw_watts),
        health = positive(power.health_percent),
    }
end

return model

-- Presentation model for `mesh.weather`. It is evaluated once per consuming
-- component, with that component's interface declaration and grants, so it
-- holds no state of its own: every function reads the service when called.
-- A view makes a reader reactive by assigning it to a global:
--     wx = computed(weather.current)
local model = {}

local found, weather = pcall(require, "mesh.weather@>=1.0")
if not found then
    weather = nil
end

local ICONS = {
    clear = "weather-clear",
    ["partly-cloudy"] = "weather-few-clouds",
    cloudy = "weather-overcast",
    fog = "weather-fog",
    drizzle = "weather-showers-scattered",
    rain = "weather-showers",
    snow = "weather-snow",
    storm = "weather-storm",
}

local function ready()
    return weather ~= nil and weather.available == true
end

local function finite(value)
    local number = tonumber(value)
    if number == nil or number ~= number or number == math.huge or number == -math.huge then
        return nil
    end
    return number
end

local function non_negative(value)
    local number = finite(value)
    if number == nil or number < 0 then
        return 0
    end
    return number
end

local function optional_non_negative(value)
    local number = finite(value)
    if number == nil or number < 0 then
        return nil
    end
    return number
end

local function current_unit()
    if weather ~= nil and type(weather.unit) == "string" and weather.unit ~= "" then
        return weather.unit
    end
    return "C"
end

local function normalize_condition(value)
    if type(value) == "string" and value ~= "" then
        return value
    end
    return "cloudy"
end

-- The semantic icon name for a weather condition and daylight flag.
function model.icon(condition, is_day)
    if type(condition) ~= "string" or condition == "" then
        return ICONS.cloudy
    end
    local key = string.lower(condition)
    if key == "clear" then
        return is_day == false and "weather-clear-night" or "weather-clear"
    end
    local exact = ICONS[key]
    if exact ~= nil then
        return exact
    end
    if string.find(key, "thunder", 1, true) or string.find(key, "storm", 1, true) then
        return "weather-storm"
    elseif string.find(key, "snow", 1, true) then
        return "weather-snow"
    elseif string.find(key, "shower", 1, true) or string.find(key, "drizzle", 1, true) then
        return "weather-showers-scattered"
    elseif string.find(key, "rain", 1, true) then
        return "weather-showers"
    elseif string.find(key, "fog", 1, true) or string.find(key, "mist", 1, true) then
        return "weather-fog"
    elseif string.find(key, "overcast", 1, true) then
        return "weather-overcast"
    elseif string.find(key, "cloud", 1, true) then
        return "weather-few-clouds"
    elseif string.find(key, "clear", 1, true) or string.find(key, "sun", 1, true) then
        return is_day == false and "weather-clear-night" or "weather-clear"
    end
    return ICONS.cloudy
end

-- Format a temperature rounded to whole degrees: "21°" without `unit`, or
-- "21°C" / "70°F" with `unit`. Returns "" for nil, non-numbers, NaN or inf.
function model.degrees(value, unit)
    local number = finite(value)
    if number == nil then
        return ""
    end
    local rounded = math.floor(number + 0.5)
    if rounded == 0 then
        rounded = 0
    end
    if type(unit) == "string" and unit ~= "" then
        return string.format("%d°%s", rounded, unit)
    end
    return string.format("%d°", rounded)
end

-- Current weather conditions.
--   available          whether conditions have been fetched
--   state              "unavailable" or the semantic `condition`
--   location           display name of the forecast location; "" when unknown
--   condition          semantic condition key
--   is_day             whether the location is in daylight
--   unit               "C" or "F"
--   temperature        current temperature in `unit`
--   temperature_text   formatted with unit ("21°C"); "" when unavailable
--   temperature_short  formatted without unit ("21°"); "" when unavailable
--   feels_like         apparent temperature in `unit`
--   feels_like_text    formatted with unit; "" when unavailable
--   feels_like_short   formatted without unit; "" when unavailable
--   high, low          optional daily extremes; nil when absent
--   high_text, low_text formatted with unit; "" when absent
--   humidity           optional relative humidity (0..100); nil when absent
--   wind_speed         optional wind speed in km/h; nil when absent
--   sunrise, sunset    optional Unix timestamps; nil when absent
--   uv_max             optional daily max UV index; nil when absent
--   updated_at         Unix timestamp of the last fetch; 0 when unknown
--   icon               semantic weather icon name
function model.current()
    if not ready() then
        return {
            available = false,
            state = "unavailable",
            location = "",
            condition = "cloudy",
            is_day = true,
            unit = "C",
            temperature = 0,
            temperature_text = "",
            temperature_short = "",
            feels_like = 0,
            feels_like_text = "",
            feels_like_short = "",
            high = nil,
            high_text = "",
            low = nil,
            low_text = "",
            humidity = nil,
            wind_speed = nil,
            sunrise = nil,
            sunset = nil,
            uv_max = nil,
            updated_at = 0,
            icon = ICONS.cloudy,
        }
    end
    local unit = current_unit()
    local condition = normalize_condition(weather.condition)
    local is_day = weather.is_day ~= false
    local temperature = finite(weather.temperature) or 0
    local feels_like = finite(weather.feels_like) or 0
    local high = finite(weather.high)
    local low = finite(weather.low)
    local humidity_raw = finite(weather.humidity)
    local humidity = humidity_raw ~= nil and math.clamp(humidity_raw, 0, 100) or nil
    return {
        available = true,
        state = condition,
        location = type(weather.location) == "string" and weather.location or "",
        condition = condition,
        is_day = is_day,
        unit = unit,
        temperature = temperature,
        temperature_text = model.degrees(temperature, unit),
        temperature_short = model.degrees(temperature),
        feels_like = feels_like,
        feels_like_text = model.degrees(feels_like, unit),
        feels_like_short = model.degrees(feels_like),
        high = high,
        high_text = model.degrees(high, unit),
        low = low,
        low_text = model.degrees(low, unit),
        humidity = humidity,
        wind_speed = optional_non_negative(weather.wind_speed),
        sunrise = optional_non_negative(weather.sunrise),
        sunset = optional_non_negative(weather.sunset),
        uv_max = optional_non_negative(weather.uv_max),
        updated_at = non_negative(weather.updated_at),
        icon = model.icon(condition, is_day),
    }
end

-- Upcoming hourly forecast entries, nearest first; empty when unavailable.
-- Optional `limit` caps the returned count.
function model.hourly(limit)
    local list = {}
    if not ready() or type(weather.hourly) ~= "table" then
        return list
    end
    local cap = nil
    if limit ~= nil then
        local n = finite(limit)
        if n == nil or n <= 0 then
            return list
        end
        cap = math.floor(n)
    end
    local unit = current_unit()
    for _, entry in weather.hourly do
        if cap ~= nil and #list >= cap then
            break
        end
        if type(entry) == "table" then
            local temp = finite(entry.temperature) or 0
            local condition = normalize_condition(entry.condition)
            list[#list + 1] = {
                time = non_negative(entry.time),
                temperature = temp,
                temperature_text = model.degrees(temp, unit),
                temperature_short = model.degrees(temp),
                condition = condition,
                icon = model.icon(condition),
            }
        end
    end
    return list
end

-- Upcoming daily forecast entries from today, in order; empty when
-- unavailable or when the provider supplies no daily forecast.
-- Optional `limit` caps the returned count.
function model.daily(limit)
    local list = {}
    if not ready() or type(weather.daily) ~= "table" then
        return list
    end
    local cap = nil
    if limit ~= nil then
        local n = finite(limit)
        if n == nil or n <= 0 then
            return list
        end
        cap = math.floor(n)
    end
    local unit = current_unit()
    for _, entry in weather.daily do
        if cap ~= nil and #list >= cap then
            break
        end
        if type(entry) == "table" then
            local low = finite(entry.low) or 0
            local high = finite(entry.high) or 0
            local condition = normalize_condition(entry.condition)
            list[#list + 1] = {
                time = non_negative(entry.time),
                low = low,
                low_text = model.degrees(low, unit),
                low_short = model.degrees(low),
                high = high,
                high_text = model.degrees(high, unit),
                high_short = model.degrees(high),
                condition = condition,
                icon = model.icon(condition, true),
            }
        end
    end
    return list
end

-- Ask the provider to fetch fresh conditions; returns whether the request
-- reached an available service.
function model.refresh()
    if not ready() then
        return false
    end
    weather.refresh()
    return true
end

return model

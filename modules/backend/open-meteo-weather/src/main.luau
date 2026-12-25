-- Open-Meteo weather provider.
--
-- Coordinates come from settings; without them the provider locates the host
-- once by IP. Forecast points are aligned to multiples of the configured step
-- in local time (18:00, 21:00, ...), so the widget never shows odd hours.

local FORECAST_POINTS = 4
local FORECAST_DAYS = 7
local RETRY_MS = 60000
-- How old a stored forecast may be and still be shown as current conditions.
local KEEP_SECONDS = 3600

state = {
    available = false, location = "", temperature = 0, feels_like = 0,
    unit = "C", condition = "cloudy", is_day = true, hourly = {}, updated_at = 0,
}

local located = nil

local function settings()
    local ok, value = pcall(mesh.config)
    return ok and type(value) == "table" and value or {}
end

local function fetch_json(url)
    local result = mesh.http_request({ url = url, timeout_ms = 15000 })
    if not result.success then
        return nil
    end
    local ok, value = pcall(mesh.json.decode, result.body or "")
    return ok and type(value) == "table" and value or nil
end

-- WMO weather interpretation codes -> the interface's semantic conditions.
local function condition_for(code)
    code = tonumber(code) or 3
    if code == 0 then return "clear" end
    if code <= 2 then return "partly-cloudy" end
    if code == 3 then return "cloudy" end
    if code == 45 or code == 48 then return "fog" end
    if code >= 51 and code <= 57 then return "drizzle" end
    if (code >= 61 and code <= 67) or (code >= 80 and code <= 82) then return "rain" end
    if (code >= 71 and code <= 77) or code == 85 or code == 86 then return "snow" end
    if code >= 95 then return "storm" end
    return "cloudy"
end

local function locate(config)
    local lat, lon = tonumber(config.latitude), tonumber(config.longitude)
    if lat and lon then
        return { latitude = lat, longitude = lon, name = tostring(config.location or "") }
    end
    if located then
        return located
    end
    local info = fetch_json("https://ipinfo.io/json")
    local ip_lat, ip_lon = tostring(info and info.loc or ""):match("^([%-%d%.]+),([%-%d%.]+)$")
    if not ip_lat then
        return nil
    end
    located = { latitude = tonumber(ip_lat), longitude = tonumber(ip_lon), name = tostring(info.city or "") }
    return located
end

local function fetch_forecast()
    local config = settings()
    local place = locate(config)
    if not place then
        mesh.log.warn("[open-meteo-weather] no location; set latitude/longitude in settings")
        return nil
    end
    local unit = config.unit == "F" and "F" or "C"
    local step = math.clamp(math.floor(tonumber(config.forecast_step_hours) or 3), 1, 6)
    local url = string.format(
        "https://api.open-meteo.com/v1/forecast?latitude=%.4f&longitude=%.4f"
            .. "&current=temperature_2m,apparent_temperature,weather_code,is_day,relative_humidity_2m,wind_speed_10m"
            .. "&daily=weather_code,temperature_2m_max,temperature_2m_min,sunrise,sunset,uv_index_max"
            .. "&forecast_days=%d&wind_speed_unit=kmh"
            .. "&hourly=temperature_2m,weather_code&forecast_hours=%d"
            .. "&timezone=auto&timeformat=unixtime&temperature_unit=%s",
        place.latitude, place.longitude, FORECAST_DAYS, step * FORECAST_POINTS + 2,
        unit == "F" and "fahrenheit" or "celsius"
    )
    local data = fetch_json(url)
    local current = data and data.current
    if type(current) ~= "table" then
        mesh.log.warn("[open-meteo-weather] forecast request failed")
        return nil
    end

    local temperature = tonumber(current.temperature_2m)
    local feels_like = tonumber(current.apparent_temperature)
    if not temperature or not feels_like then return nil end

    local offset = tonumber(data.utc_offset_seconds) or 0
    local hourly = {}
    local times = data.hourly and data.hourly.time or {}
    local temps = data.hourly and data.hourly.temperature_2m or {}
    local codes = data.hourly and data.hourly.weather_code or {}
    for index, time in times do
        local temperature = tonumber(temps[index])
        if type(time) ~= "number" or not temperature then continue end
        local local_hour = math.floor(((time + offset) % 86400) / 3600)
        if time > (current.time or 0) and local_hour % step == 0 and #hourly < FORECAST_POINTS then
            hourly[#hourly + 1] = {
                time = time,
                temperature = temperature,
                condition = condition_for(codes[index]),
            }
        end
    end

    local daily = type(data.daily) == "table" and data.daily or {}
    local function series(field)
        return type(daily[field]) == "table" and daily[field] or {}
    end
    local function today(field)
        return tonumber(series(field)[1])
    end
    local days = {}
    local lows, highs, day_codes = series("temperature_2m_min"), series("temperature_2m_max"), series("weather_code")
    for index, time in series("time") do
        local low, high = tonumber(lows[index]), tonumber(highs[index])
        if type(time) == "number" and low and high then
            days[#days + 1] = { time = time, low = low, high = high, condition = condition_for(day_codes[index]) }
        end
    end
    return {
        humidity = tonumber(current.relative_humidity_2m),
        wind_speed = tonumber(current.wind_speed_10m),
        high = today("temperature_2m_max"),
        low = today("temperature_2m_min"),
        sunrise = today("sunrise"),
        sunset = today("sunset"),
        uv_max = today("uv_index_max"),
        available = true,
        location = place.name,
        temperature = temperature,
        feels_like = feels_like,
        unit = unit,
        condition = condition_for(current.weather_code),
        is_day = current.is_day ~= 0,
        hourly = hourly,
        daily = #days > 0 and days or nil,
        updated_at = os.time(),
    }
end

local latest_request = 0
-- Settings the published forecast was asked for.
local fetched_with = nil

local function request_key()
    local config = settings()
    local parts = {}
    for _, name in { "latitude", "longitude", "location", "unit", "forecast_step_hours" } do
        parts[#parts + 1] = tostring(config[name])
    end
    return table.concat(parts, "\n")
end

local function interval_seconds()
    return math.max(5, tonumber(settings().interval_minutes) or 15) * 60
end

local function refresh(self)
    latest_request += 1
    local request, key = latest_request, request_key()
    local forecast = fetch_forecast()
    -- A manual refresh and a settings-triggered poll can await HTTP concurrently.
    if request == latest_request then
        if forecast then
            state, fetched_with = forecast, key
            self.storage.forecast = { key = key, state = forecast }
        end
        mesh.service.set_poll_interval(forecast and interval_seconds() * 1000 or RETRY_MS)
    end
    return forecast ~= nil
end

-- Seconds until the published forecast is due again; nil when it is due now.
local function fresh_for()
    if fetched_with ~= request_key() then return nil end
    local age = os.time() - state.updated_at
    local remaining = interval_seconds() - age
    return age >= 0 and remaining > 0 and remaining or nil
end

-- Publishes the last forecast without waiting for the network: a profile
-- switch waits for its providers to start. The host polls right after this.
function start(self)
    local saved = self.storage.forecast
    if type(saved) ~= "table" or type(saved.state) ~= "table" or saved.key ~= request_key() then return end
    local age = os.time() - (tonumber(saved.state.updated_at) or 0)
    if age >= 0 and age < KEEP_SECONDS then
        state, fetched_with = saved.state, saved.key
    end
end

function on_poll(self)
    local remaining = fresh_for()
    if remaining then
        mesh.service.set_poll_interval(remaining * 1000)
        return
    end
    refresh(self)
end

function on_command_refresh(self)
    local ok = refresh(self)
    return { ok = ok, error = ok and "" or "forecast request failed" }
end

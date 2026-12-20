local test = require("mesh.test")
local real_require = require

local function load_with(service)
    require = function(name)
        if name == "mesh.weather@>=1.0" then
            if service == nil then
                error("service unavailable")
            end
            return service
        end
        return real_require(name)
    end
    local ok, result = pcall(real_require, "@mesh/weather/model")
    require = real_require
    assert(ok, result)
    return result
end

test("icon maps all contract conditions including night clear", function(h)
    local weather = load_with(nil)
    h.expect(weather.icon("clear", true)).equals("weather-clear")
    h.expect(weather.icon("clear", false)).equals("weather-clear-night")
    h.expect(weather.icon("clear")).equals("weather-clear")
    h.expect(weather.icon("partly-cloudy")).equals("weather-few-clouds")
    h.expect(weather.icon("cloudy")).equals("weather-overcast")
    h.expect(weather.icon("fog")).equals("weather-fog")
    h.expect(weather.icon("drizzle")).equals("weather-showers-scattered")
    h.expect(weather.icon("rain")).equals("weather-showers")
    h.expect(weather.icon("snow")).equals("weather-snow")
    h.expect(weather.icon("storm")).equals("weather-storm")
    h.expect(weather.icon("unknown")).equals("weather-overcast")
    h.expect(weather.icon(nil)).equals("weather-overcast")
end)

test("degrees formats whole numbers and guards invalid inputs", function(h)
    local weather = load_with(nil)
    h.expect(weather.degrees(21.4)).equals("21°")
    h.expect(weather.degrees(21.6, "C")).equals("22°C")
    h.expect(weather.degrees(-3.7, "F")).equals("-4°F")
    h.expect(weather.degrees(-0.1, "C")).equals("0°C")
    h.expect(weather.degrees(nil, "C")).equals("")
    h.expect(weather.degrees("bad", "C")).equals("")
    h.expect(weather.degrees(0 / 0, "C")).equals("")
    h.expect(weather.degrees(math.huge, "C")).equals("")
end)

test("unavailable service returns safe defaults and drops refresh", function(h)
    local weather = load_with({ available = false, refresh = function() end })
    local cur = weather.current()
    h.expect(cur.available).equals(false)
    h.expect(cur.state).equals("unavailable")
    h.expect(cur.temperature_text).equals("")
    h.expect(cur.icon).equals("weather-overcast")
    h.expect(weather.hourly()).equals({})
    h.expect(weather.daily()).equals({})
    h.expect(weather.refresh()).equals(false)
end)

test("current, hourly, daily and refresh read live weather state", function(h)
    local refreshed = 0
    local weather = load_with({
        available = true,
        location = "Bratislava",
        temperature = 19.6,
        feels_like = 18.2,
        unit = "C",
        condition = "clear",
        is_day = false,
        humidity = 64,
        wind_speed = 11.5,
        high = 23.4,
        low = 12.1,
        sunrise = 1700000000,
        sunset = 1700040000,
        uv_max = 5.5,
        updated_at = 1700050000,
        hourly = {
            { time = 1700053600, temperature = 18.4, condition = "partly-cloudy" },
            { time = 1700064400, temperature = 16.9, condition = "rain" },
            { time = 1700075200, temperature = 15.1, condition = "storm" },
        },
        daily = {
            { time = 1700000000, low = 12.1, high = 23.4, condition = "clear" },
            { time = 1700086400, low = 10.8, high = 20.2, condition = "rain" },
        },
        refresh = function()
            refreshed += 1
        end,
    })

    local cur = weather.current()
    h.expect(cur.available).equals(true)
    h.expect(cur.state).equals("clear")
    h.expect(cur.icon).equals("weather-clear-night")
    h.expect(cur.temperature_text).equals("20°C")
    h.expect(cur.temperature_short).equals("20°")
    h.expect(cur.feels_like_text).equals("18°C")
    h.expect(cur.high_text).equals("23°C")
    h.expect(cur.low_text).equals("12°C")
    h.expect(cur.humidity).equals(64)
    h.expect(cur.wind_speed).equals(11.5)
    h.expect(cur.uv_max).equals(5.5)

    local hours = weather.hourly(2)
    h.expect(hours).count(2)
    h.expect(hours[1].icon).equals("weather-few-clouds")
    h.expect(hours[1].temperature_short).equals("18°")
    h.expect(hours[2].icon).equals("weather-showers")
    h.expect(hours[2].temperature_text).equals("17°C")
    h.expect(weather.hourly(0)).equals({})

    local days = weather.daily(1)
    h.expect(days).count(1)
    h.expect(days[1].icon).equals("weather-clear")
    h.expect(days[1].high_text).equals("23°C")
    h.expect(days[1].low_short).equals("12°")

    h.expect(weather.refresh()).equals(true)
    h.expect(refreshed).equals(1)
end)

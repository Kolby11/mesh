local test = require("mesh.test")
local clock = require("@mesh/clock/model")

local cycle = "h23"
mesh = { locale = {
    hour_cycle = function() return cycle end,
    format_time = function(now) return "čas " .. tostring(now) end,
    format_weekday = function(_, style) return style == "short" and "št" or "štvrtok" end,
    format_month = function(_, style) return style == "short" and "feb" or "február" end,
} }

local function at_hour(hour)
    local reference = os.time({ year = 2024, month = 2, day = 15, hour = 12, min = 5, sec = 9 })
    for offset = 0, 23 do
        local stamp = reference + offset * 3600
        if os.date("*t", stamp).hour == hour then return stamp end
    end
    error("no local timestamp for hour " .. tostring(hour))
end

test("the day-part changes at the exact greeting boundaries", function(h)
    for hour = 0, 23 do
        local expected = hour <= 4 and "night" or hour <= 11 and "morning" or hour <= 17 and "afternoon" or hour <= 21 and "evening" or "late"
        h.expect(clock.day_part(hour)).equals(expected)
    end
end)

test("midnight and noon respond to a cycle change without disturbing clock digits", function(h)
    for _, hour in { 0, 1, 11, 12, 13, 23 } do
        local stamp = at_hour(hour)
        local suffix = os.date("%M%S", stamp)
        cycle = "h12"
        local short = clock.parts(stamp)
        h.expect(short.hour24).equals(hour)
        h.expect(short.hour).equals(hour % 12 == 0 and 12 or hour % 12)
        h.expect(short.period).equals(hour < 12 and "AM" or "PM")
        h.expect(table.concat(short.digits)).equals(string.format("%02d", short.hour) .. suffix)
        cycle = "h23"
        local full = clock.parts(stamp)
        h.expect(full.hour).equals(hour)
        h.expect(full.h12).falsy()
        h.expect(full.period).equals("")
        h.expect(table.concat(full.digits)).equals(os.date("%H%M%S", stamp))
        h.expect(full.day_part).equals(short.day_part)
    end
end)

test("locale strings stay intact alongside numerical date and leap-year fields", function(h)
    cycle = "h23"
    for _, year in { 2000, 2023, 2024, 2100 } do
        local stamp = os.time({ year = year, month = 2, day = 15, hour = 12 })
        local parts = clock.parts(stamp)
        h.expect(parts.days_in_year).equals((year == 2000 or year == 2024) and 366 or 365)
        h.expect(parts.yearday).equals(tonumber(os.date("%j", stamp)))
        h.expect(parts.dd .. "/" .. parts.mo).equals(os.date("%d/%m", stamp))
        h.expect(parts.time).equals("čas " .. tostring(stamp))
        h.expect(parts.weekday_name).equals("štvrtok")
        h.expect(parts.weekday_short).equals("št")
        h.expect(parts.month_name).equals("február")
        h.expect(parts.month_short).equals("feb")
    end
end)

local calendar = {}

-- Luau's os.time(table) treats the fields as UTC. UTC noon is already
-- tomorrow in some zones. Recheck the offset if the adjustment crosses DST.
function calendar.noon(year, month, day)
    local target = os.time({ year = year, month = month, day = day, hour = 12 })
    local stamp = target
    for _ = 1, 2 do
        local difference = target - os.time(os.date("*t", stamp))
        if difference == 0 then break end
        stamp += difference
    end
    return stamp
end

function calendar.day(now)
    local today = os.date("*t", now)
    return calendar.noon(today.year, today.month, today.day)
end

function calendar.first(now, shift)
    local today = os.date("*t", now)
    return calendar.noon(today.year, today.month + shift, 1)
end

function calendar.title(first)
    return mesh.locale.format_month(first) .. " " .. os.date("%Y", first)
end

-- os.date's wday counts Sunday as 1.
local starts = { sunday = 1, monday = 2, saturday = 7 }

local function week_start(start)
    if start == nil and mesh.locale.first_day then start = mesh.locale.first_day() end
    return starts[start] or starts.monday
end

function calendar.weekdays(start)
    local first = week_start(start)
    local names = {}
    -- 7 January 2024 was a Sunday.
    for index = 0, 6 do
        local text = mesh.locale.format_weekday(calendar.noon(2024, 1, 6 + first + index), "short")
        local weekday = (first + index + 5) % 7 + 1
        names[index + 1] = { id = index, text = text, weekday = weekday, weekend = weekday >= 6 }
    end
    return names
end

function calendar.cells(now, first, start)
    local month = os.date("*t", first)
    local lead = (month.wday - week_start(start)) % 7
    local today = os.date("*t", now)
    local days = {}
    for index = 1, 42 do
        local instant = calendar.noon(month.year, month.month, index - lead)
        local day = os.date("*t", instant)
        days[index] = {
            id = index,
            stamp = instant,
            text = tostring(day.day),
            label = mesh.locale.format_date(instant, "full"),
            inside = day.month == month.month,
            today = day.year == today.year and day.yday == today.yday,
            weekend = day.wday == 1 or day.wday == 7,
        }
    end
    return days
end

function calendar.weeks(now, first, start, compact)
    local days = calendar.cells(now, first, start)
    local weeks = {}
    local rows = compact and not days[36].inside and 5 or 6
    for week = 0, rows - 1 do
        local first_index = week * 7 + 1
        weeks[week + 1] = {
            id = week,
            days = table.move(days, first_index, first_index + 6, 1, {}),
        }
    end
    return weeks
end

return calendar

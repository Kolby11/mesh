local test = require("mesh.test")
local calendar = require("@mesh/clock/calendar")

mesh = { locale = {
    format_month = function(stamp) return "Month " .. os.date("%m", stamp) end,
    format_weekday = function(stamp, style) return style .. os.date("%w", stamp) end,
    format_date = function(stamp, style) return style .. os.date("%Y-%m-%d", stamp) end,
} }

local date = calendar.noon

test("the first day can cross a year boundary without overflowing a short month", function(h)
    local january = date(2025, 1, 31)
    h.expect(calendar.first(january, 1)).equals(date(2025, 2, 1))
    h.expect(calendar.title(calendar.first(january, -1))).equals("Month 12 2024")
    h.expect(calendar.title(calendar.first(date(2024, 12, 31), 1))).equals("Month 01 2025")
    h.expect(calendar.first(january, 13)).equals(date(2026, 2, 1))
end)

test("Monday headings align with every day in a six-week grid through clock changes", function(h)
    local headings = calendar.weekdays()
    h.expect(headings).count(7)
    for index, name in headings do
        h.expect(name.text).equals("short" .. tostring(index % 7))
        h.expect(name.id).equals(index - 1)
    end
    for _, month in { 1, 3, 10, 12 } do
        local now = date(2024, month, 20)
        local weeks = calendar.weeks(now, calendar.first(now, 0))
        h.expect(weeks).count(6)
        local lead = (os.date("*t", date(2024, month, 1)).wday - 2) % 7
        local marked = 0
        for row, week in weeks do
            h.expect(week.id).equals(row - 1)
            h.expect(week.days).count(7)
            for column, day in week.days do
                local instant = date(2024, month, (row - 1) * 7 + column - lead)
                h.expect(day.id).equals((row - 1) * 7 + column)
                h.expect(day.stamp).equals(instant)
                h.expect(day.label).equals("full" .. os.date("%Y-%m-%d", instant))
                h.expect(day.text).equals(tostring(os.date("*t", instant).day))
                h.expect(day.inside).equals(os.date("*t", instant).month == month)
                if day.today then
                    marked += 1
                    h.expect(instant).equals(now)
                end
            end
        end
        h.expect(marked).equals(1)
    end
end)

test("February honors leap centuries and marks today even on an adjacent page", function(h)
    for _, year in { 2000, 2024, 2100 } do
        local now = date(year, 3, 1)
        local weeks = calendar.weeks(now, calendar.first(now, -1))
        local count, marked = 0, 0
        for _, week in weeks do
            for _, day in week.days do
                if day.inside then count += 1 end
                if day.today then
                    marked += 1
                    h.expect(day.inside).falsy()
                    h.expect(day.text).equals("1")
                end
            end
        end
        h.expect(count).equals(year == 2100 and 28 or 29)
        h.expect(marked).equals(1)
        h.expect(calendar.weeks(now, calendar.first(now, -13))[6].days[1].today).falsy()
    end
end)

test("the configured week start aligns headings and dates", function(h)
    local now = date(2024, 1, 1)
    local first = calendar.first(now, 0)
    for _, sample in {
        { start = "monday", weekday = 1, lead = 0 },
        { start = "saturday", weekday = 6, lead = 2 },
        { start = "sunday", weekday = 0, lead = 1 },
        { start = "unknown", weekday = 1, lead = 0 },
    } do
        local names = calendar.weekdays(sample.start)
        local weeks = calendar.weeks(now, first, sample.start)
        for column, day in weeks[1].days do
            h.expect(names[column].text).equals("short" .. tostring((sample.weekday + column - 1) % 7))
            h.expect(names[column].weekday).equals((sample.weekday + column - 2) % 7 + 1)
            h.expect(day.weekend).equals(names[column].weekend)
            h.expect(day.today).equals(column == sample.lead + 1)
            h.expect(day.label).equals("full" .. os.date("%Y-%m-%d", date(2024, 1, column - sample.lead)))
        end
    end
end)

test("normalized month and day fields reach local noon even near a UTC or DST boundary", function(h)
    for _, sample in {
        { 2024, 1, 1, "2024-01-01" },
        { 2024, 3, 0, "2024-02-29" },
        { 2024, 3, 10, "2024-03-10" },
        { 2024, 3, 31, "2024-03-31" },
        { 2024, 10, 27, "2024-10-27" },
        { 2024, 11, 3, "2024-11-03" },
        { 2024, 13, 1, "2025-01-01" },
    } do
        h.expect(os.date("%Y-%m-%d %H:%M", calendar.noon(sample[1], sample[2], sample[3])))
            .equals(sample[4] .. " 12:00")
    end
end)

test("compact calendars only drop a trailing week of adjacent dates", function(h)
    local now = date(2024, 1, 1)
    local february = calendar.first(now, 1)
    local september = calendar.first(now, 8)
    h.expect(calendar.weeks(now, february, "monday", true)).count(5)
    h.expect(calendar.weeks(now, september, "monday", true)).count(6)
    h.expect(calendar.weeks(now, september, "sunday", true)).count(5)
    h.expect(calendar.weeks(now, february, "sunday")).count(6)
end)

test("locale week changes move the heading and day together while explicit input stays pinned", function(h)
    local now = date(2024, 1, 1)
    local first = calendar.first(now, 0)
    local mode = "saturday"
    mesh.locale.first_day = function() return mode end
    h.expect(calendar.weekdays()[1].weekday).equals(6)
    h.expect(calendar.cells(now, first)[3].today).truthy()
    mode = "sunday"
    h.expect(calendar.weekdays()[1].weekday).equals(7)
    h.expect(calendar.cells(now, first)[2].today).truthy()
    h.expect(calendar.weekdays("monday")[1].weekday).equals(1)
    h.expect(calendar.cells(now, first, "monday")[1].today).truthy()
    mesh.locale.first_day = nil
end)

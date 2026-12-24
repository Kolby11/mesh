local test = require("mesh.test")
local week = require("@mesh/paper-page/week")

local function iso(year, month, day)
    local date = os.date("*t", os.time({ year = year, month = month, day = day, hour = 12 }))
    return week.iso(date.year, date.yday, date.wday)
end

test("the almanac week follows ISO 8601 around the new year", function(h)
    h.expect(iso(2026, 1, 1)).equals(1)
    h.expect(iso(2026, 12, 31)).equals(53)
    h.expect(iso(2027, 1, 1)).equals(53)
    h.expect(iso(2027, 1, 4)).equals(1)
    h.expect(iso(2022, 1, 1)).equals(52)
    h.expect(iso(2024, 12, 30)).equals(1)
end)

local test = require("mesh.test")
local real_require = require

local function load_with(service)
    require = function(name)
        if name == "mesh.calendar@>=1.0" then
            if service == nil then error("service unavailable") end
            return service
        end
        return real_require(name)
    end
    local ok, result = pcall(real_require, "@mesh/calendar/model")
    require = real_require
    assert(ok, result)
    return result
end

test("without a provider there are no events", function(h)
    local calendar = load_with(nil)
    h.expect(calendar.available()).equals(false)
    h.expect(calendar.upcoming(h.now())).count(0)
    h.expect(calendar.refresh()).equals(false)
end)

test("upcoming sorts by start, drops finished events and honours the limit", function(h)
    local now = h.now()
    local calendar = load_with({ available = true, upcoming = {
        { id = "late", title = "Later", start = now + 7200, finish = now + 9000 },
        { id = "gone", title = "Over", start = now - 7200, finish = now - 3600 },
        { id = "running", title = "Running", start = now - 600, finish = now + 600 },
        { id = "soon", title = "Soon", start = now + 60.5, finish = now + 120 },
        { id = "broken", title = "No start" },
    } })
    local list = calendar.upcoming(now)
    h.expect(list).count(3)
    h.expect(list[1].id).equals("running")
    h.expect(list[2].id).equals("soon")
    h.expect(list[3].id).equals("late")
    h.expect(list[2].start).equals(math.floor(now + 60.5))
    h.expect(list[1].location).equals("")
    h.expect(calendar.upcoming(now, 2)).count(2)
end)

-- Use a consistent local hour for the synthetic event boundaries.
local function noon(h, offset)
    local now = h.now()
    local today = os.date("*t", now)
    return now - today.hour * 3600 - today.min * 60 - today.sec + (offset * 24 + 12) * 3600
end

local function midnight(h, offset)
    local stamp = noon(h, offset)
    local parts = os.date("*t", stamp)
    return stamp - parts.hour * 3600 - parts.min * 60 - parts.sec
end

test("days away counts local calendar days", function(h)
    local now = midnight(h, 0) + 9 * 3600
    local calendar = load_with({ available = true, upcoming = {
        { id = "a", title = "Tonight", start = midnight(h, 0) + 23 * 3600, finish = midnight(h, 0) + 23 * 3600 + 600 },
        { id = "b", title = "Early tomorrow", start = midnight(h, 1) + 3600, finish = midnight(h, 1) + 7200 },
        { id = "c", title = "Next week", start = noon(h, 7), finish = noon(h, 7) + 3600 },
    } })
    local list = calendar.upcoming(now)
    h.expect(list[1].days_away).equals(0)
    h.expect(list[2].days_away).equals(1)
    h.expect(list[3].days_away).equals(7)
    h.expect(list[1].day).equals(calendar.day_of(now))
end)

test("busy days cover every day of a long event but not the midnight it ends on", function(h)
    local calendar = load_with({ available = true, upcoming = {
        { id = "trip", title = "Trip", start = noon(h, 2), finish = midnight(h, 4) + 8 * 3600 },
        { id = "day", title = "Day off", start = midnight(h, 10), finish = midnight(h, 11), all_day = true },
    } })
    local days = calendar.busy_days()
    h.expect(days[calendar.day_of(noon(h, 1))]).equals(nil)
    h.expect(days[calendar.day_of(noon(h, 2))]).equals(true)
    h.expect(days[calendar.day_of(noon(h, 3))]).equals(true)
    h.expect(days[calendar.day_of(noon(h, 4))]).equals(true)
    h.expect(days[calendar.day_of(noon(h, 5))]).equals(nil)
    h.expect(days[calendar.day_of(noon(h, 10))]).equals(true)
    h.expect(days[calendar.day_of(noon(h, 11))]).equals(nil)
end)

test("a point event marks exactly the local date containing its timestamp", function(h)
    local now = h.now()
    local calendar = load_with({ available = true, upcoming = {
        { id = "point", start = now, finish = now },
    } })
    local busy = calendar.busy_days()
    h.expect(busy[calendar.day_of(now)]).truthy()
    local count = 0
    for _ in busy do count += 1 end
    h.expect(count).equals(1)
end)

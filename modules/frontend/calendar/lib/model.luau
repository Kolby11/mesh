-- Model for `mesh.calendar`. It holds no state: every function reads the
-- service when called, so a view stays reactive by calling it in an effect.
-- Days are local calendar days; formatting dates and times is the view's.
local model = {}

local found, calendar = pcall(require, "mesh.calendar@>=1.0")
if not found then
    calendar = nil
end

local MAX_SPAN_DAYS = 62

local function ready()
    return calendar ~= nil and calendar.available == true
end

local function finite(value)
    local number = tonumber(value)
    if number == nil or number ~= number or number == math.huge or number == -math.huge then return nil end
    return number
end

local function day_key(parts)
    return parts.year * 10000 + parts.month * 100 + parts.day
end

function model.available()
    return ready()
end

-- `YYYYMMDD` as a number for the local day holding `instant`.
function model.day_of(instant)
    return day_key(os.date("*t", instant))
end

-- Events that have not ended at `now`, in start order, with `start` and
-- `finish` in whole seconds. `day` is the local day
-- an event starts on and `days_away` counts days from today (0 is today;
-- negative for an event already running).
function model.upcoming(now, limit)
    local list = {}
    if not ready() or type(calendar.upcoming) ~= "table" then return list end
    local today = os.date("*t", now)
    local today_noon = os.time({ year = today.year, month = today.month, day = today.day, hour = 12 })
    for _, event in calendar.upcoming do
        local start = type(event) == "table" and finite(event.start)
        if start then
            -- Whole seconds: the locale formatters take integral timestamps.
            start = math.floor(start)
            local finish = math.max(math.floor(finite(event.finish) or start), start)
            if finish > now or (finish == start and start >= now) then
                local parts = os.date("*t", start)
                local noon = os.time({ year = parts.year, month = parts.month, day = parts.day, hour = 12 })
                list[#list + 1] = {
                    id = tostring(event.id or #list + 1),
                    title = tostring(event.title or ""),
                    location = tostring(event.location or ""),
                    start = start,
                    finish = finish,
                    all_day = event.all_day == true,
                    calendar = tostring(event.calendar or ""),
                    day = day_key(parts),
                    days_away = math.floor((noon - today_noon) / 86400 + 0.5),
                }
            end
        end
    end
    table.sort(list, function(a, b)
        if a.start ~= b.start then return a.start < b.start end
        return a.id < b.id
    end)
    if limit and #list > limit then
        for index = #list, limit + 1, -1 do list[index] = nil end
    end
    return list
end

-- Set of `YYYYMMDD` local days on which any published event takes place.
function model.busy_days()
    local days = {}
    if not ready() or type(calendar.upcoming) ~= "table" then return days end
    for _, event in calendar.upcoming do
        local start = type(event) == "table" and finite(event.start)
        if start then
            local finish = math.max(finite(event.finish) or start, start)
            -- An event ending at midnight does not occupy the day it ends on.
            local last = finish > start and finish - 1 or start
            local parts = os.date("*t", start)
            for offset = 0, MAX_SPAN_DAYS do
                local noon = os.time({ year = parts.year, month = parts.month, day = parts.day + offset, hour = 12 })
                -- These are already local date fields. Normalize overflow
                -- with the same UTC convention Luau uses for os.time(table).
                local key = day_key(os.date("!*t", noon))
                if offset > 0 and key > model.day_of(last) then break end
                days[key] = true
            end
        end
    end
    return days
end

function model.refresh()
    if not ready() then return false end
    calendar.refresh()
    return true
end

return model

-- Presentation model for wall-clock time. It reads no service and holds no
-- state: `parts` turns a timestamp into plain data, and each view keeps its
-- own ticker:
--     now = os.time()
--     task.every(60000, function() now = os.time() end, { align = "minute" })
--     time = computed(function() return clock.parts(now) end)
-- The hour cycle is the shell's one preference, `mesh.locale.hour_cycle()`;
-- a reader inside `effect` or `computed` re-runs when it or the locale changes.
local model = {}

local function two(number)
    return string.format("%02d", number)
end

local function leap(year)
    return year % 4 == 0 and (year % 100 ~= 0 or year % 400 == 0)
end

-- The part of the day an hour (0..23) falls in: "night" before 5, "morning"
-- before 12, "afternoon" before 18, "evening" before 22, then "late".
function model.day_part(hour24)
    if hour24 < 5 then
        return "night"
    elseif hour24 < 12 then
        return "morning"
    elseif hour24 < 18 then
        return "afternoon"
    elseif hour24 < 22 then
        return "evening"
    end
    return "late"
end

-- A timestamp (an `os.time()` value; the current time when omitted) in the
-- host's local zone.
--   now            the timestamp
--   h12            whether the active hour cycle is the 12-hour one
--   hour           the hour as displayed: 1..12 in h12, 0..23 otherwise
--   hour24         the hour, 0..23
--   minute         0..59
--   second         0..59
--   hh, mm, ss     `hour`, `minute` and `second` as two characters, zero-padded
--   digits         the six characters of `hh`, `mm` and `ss`, one per entry,
--                  for flap and segment displays
--   period         "AM" or "PM" in h12, "" otherwise
--   day_part       `day_part(hour24)`
--   year           four-digit year
--   month          1..12
--   day            day of the month, 1..31
--   weekday        1..7, Sunday is 1
--   yearday        day of the year, 1..366
--   days_in_year   365 or 366
--   dd, mo         `day` and `month` as two characters, zero-padded
--   time           hours and minutes formatted for the locale and hour cycle;
--                  a whole string, never to be split
--   weekday_name   the locale's weekday name, in its own casing
--   weekday_short  its abbreviation
--   month_name     the locale's stand-alone month name
--   month_short    its abbreviation
function model.parts(now)
    now = now or os.time()
    local date = os.date("*t", now)
    local h12 = mesh.locale.hour_cycle() ~= "h23"
    local hour = h12 and (date.hour + 11) % 12 + 1 or date.hour
    local hh, mm, ss = two(hour), two(date.min), two(date.sec)
    local digits = {}
    for char in string.gmatch(hh .. mm .. ss, ".") do
        digits[#digits + 1] = char
    end
    return {
        now = now,
        h12 = h12,
        hour = hour,
        hour24 = date.hour,
        minute = date.min,
        second = date.sec,
        hh = hh,
        mm = mm,
        ss = ss,
        digits = digits,
        period = h12 and (date.hour < 12 and "AM" or "PM") or "",
        day_part = model.day_part(date.hour),
        year = date.year,
        month = date.month,
        day = date.day,
        weekday = date.wday,
        yearday = date.yday,
        days_in_year = leap(date.year) and 366 or 365,
        dd = two(date.day),
        mo = two(date.month),
        time = mesh.locale.format_time(now),
        weekday_name = mesh.locale.format_weekday(now),
        weekday_short = mesh.locale.format_weekday(now, "short"),
        month_name = mesh.locale.format_month(now),
        month_short = mesh.locale.format_month(now, "short"),
    }
end

return model

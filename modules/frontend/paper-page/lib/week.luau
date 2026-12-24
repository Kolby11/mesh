-- Calendar rules for the page that need no service.
local week = {}

local function year_length(year)
    return (year % 4 == 0 and (year % 100 ~= 0 or year % 400 == 0)) and 366 or 365
end

-- The ISO 8601 week of a date: the week holding the year's first Thursday is
-- week 1. `yearday` counts from 1 and `weekday` from Sunday = 1, as in
-- `os.date("*t")`.
function week.iso(year, yearday, weekday)
    local iso_weekday = (weekday + 5) % 7 + 1
    local function number(day)
        return math.floor((day - iso_weekday + 10) / 7)
    end
    local result = number(yearday)
    if result < 1 then
        return number(yearday + year_length(year - 1))
    end
    if result == 53 and year_length(year) - yearday < 4 - iso_weekday then
        return 1
    end
    return result
end

return week

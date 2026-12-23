-- Upcoming events from the `.ics` files of one local directory.
--
-- Read: VEVENT with DTSTART, DTEND or DURATION, SUMMARY, LOCATION, UID,
-- STATUS, EXDATE and RRULE. Repeats: DAILY, WEEKLY (with BYDAY), and MONTHLY
-- or YEARLY on the start's own day; INTERVAL, COUNT and UNTIL apply. Any other
-- rule part (BYMONTHDAY, BYSETPOS, ...) leaves only the first occurrence.
-- A time with a TZID is read as local wall time: VTIMEZONE is not
-- interpreted. Changed single occurrences (RECURRENCE-ID) are skipped.

local READ = [=[d="$2"
if [ "$d" = "-" ]; then d="${XDG_DATA_HOME:-$HOME/.local/share}/mesh/calendars"; fi
[ "$d" = "~" ] && d="$HOME"
[ "${d#"~/"}" != "$d" ] && d="$HOME/${d#"~/"}"
[ -d "$d" ] || exit 3
printf '%s\n' "$d"
if [ "$1" = list ]; then
    find -L "$d" -maxdepth 1 -type f -regex '.+\.ics' -printf '%s:%T@:%p\n' | sort
    exit 0
fi
find -L "$d" -maxdepth 1 -type f -regex '.+\.ics' | sort | head -n 32 | while IFS= read -r f; do
    printf '\036%s\n' "$f"
    head -c 262144 -- "$f"
    printf '\n'
done]=]
local MISSING_DIRECTORY = 3
local POLL_MS = 60000
local MAX_EVENTS = 200
local MAX_OCCURRENCE_STEPS = 20000
local DAY = 86400
local WEEKDAYS = { SU = 0, MO = 1, TU = 2, WE = 3, TH = 4, FR = 5, SA = 6 }

state = { available = false, source = "", upcoming = {} }

local listing = nil
local calendars = {}

local function settings()
    local ok, value = pcall(mesh.config)
    return ok and type(value) == "table" and value or {}
end

-- Days since 1970-01-01 in the proleptic Gregorian calendar.
local function days_from_civil(year, month, day)
    if month <= 2 then year = year - 1 end
    local era = math.floor(year / 400)
    local yoe = year - era * 400
    local shifted = month > 2 and month - 3 or month + 9
    local doy = math.floor((153 * shifted + 2) / 5) + day - 1
    local doe = yoe * 365 + math.floor(yoe / 4) - math.floor(yoe / 100) + doy
    return era * 146097 + doe - 719468
end

local function civil_from_days(days)
    local z = days + 719468
    local era = math.floor(z / 146097)
    local doe = z - era * 146097
    local yoe = math.floor((doe - math.floor(doe / 1460) + math.floor(doe / 36524) - math.floor(doe / 146096)) / 365)
    local doy = doe - (365 * yoe + math.floor(yoe / 4) - math.floor(yoe / 100))
    local shifted = math.floor((5 * doy + 2) / 153)
    local day = doy - math.floor((153 * shifted + 2) / 5) + 1
    local month = shifted < 10 and shifted + 3 or shifted - 9
    local year = yoe + era * 400
    if month <= 2 then year = year + 1 end
    return year, month, day
end

local function days_in_month(year, month)
    local next_year, next_month = year, month + 1
    if next_month > 12 then next_year, next_month = year + 1, 1 end
    return days_from_civil(next_year, next_month, 1) - days_from_civil(year, month, 1)
end

local function local_offset(instant)
    local parts = os.date("*t", instant)
    local wall = days_from_civil(parts.year, parts.month, parts.day) * DAY + parts.hour * 3600 + parts.min * 60 + parts.sec
    return wall - instant
end

-- The instant at which the local clock shows this wall time. The offset is
-- taken twice so a time on the far side of a DST change resolves correctly.
local function instant_of(days, seconds, utc)
    local wall = days * DAY + seconds
    if utc then return wall end
    return wall - local_offset(wall - local_offset(wall))
end

local function parse_time(value, params)
    local year, month, day, rest = value:match("^(%d%d%d%d)(%d%d)(%d%d)(.*)$")
    if not year then return nil end
    year, month, day = tonumber(year), tonumber(month), tonumber(day)
    if month < 1 or month > 12 or day < 1 or day > days_in_month(year, month) then return nil end
    local days = days_from_civil(year, month, day)
    if rest == "" or params:upper():find("VALUE=DATE", 1, true) and not params:upper():find("VALUE=DATE-TIME", 1, true) then
        return { days = days, seconds = 0, date = true, utc = false }
    end
    local hour, minute, second, zone = rest:match("^T(%d%d)(%d%d)(%d%d)(Z?)$")
    if not hour then return nil end
    return {
        days = days,
        seconds = tonumber(hour) * 3600 + tonumber(minute) * 60 + tonumber(second),
        date = false,
        utc = zone == "Z",
    }
end

local function parse_duration(value)
    local sign, body = value:match("^([+-]?)P(.+)$")
    if not body then return nil end
    local total = 0
    local date_part, time_part = body:match("^([^T]*)T?(.*)$")
    for amount, unit in date_part:gmatch("(%d+)([WD])") do
        total = total + tonumber(amount) * (unit == "W" and 7 * DAY or DAY)
    end
    for amount, unit in time_part:gmatch("(%d+)([HMS])") do
        total = total + tonumber(amount) * (unit == "H" and 3600 or unit == "M" and 60 or 1)
    end
    return sign == "-" and -total or total
end

local function unescape(value)
    local text = value:gsub("\\([nN,;\\])", function(code)
        if code == "n" or code == "N" then return " " end
        return code
    end)
    text = text:gsub("%s+", " "):gsub("^ ", ""):gsub(" $", "")
    return text
end

local function parse_rule(value)
    local rule = { interval = 1 }
    for name, part in value:gmatch("([^=;]+)=([^;]*)") do
        local key = name:upper()
        if key == "FREQ" then
            rule.freq = part:upper()
        elseif key == "INTERVAL" then
            rule.interval = math.max(1, math.floor(tonumber(part) or 1))
        elseif key == "COUNT" then
            rule.count = math.floor(tonumber(part) or 0)
        elseif key == "UNTIL" then
            rule.until_time = parse_time(part, "")
        elseif key == "BYDAY" then
            rule.byday = {}
            for code in part:gmatch("[^,]+") do
                local weekday = WEEKDAYS[code:upper()]
                if weekday == nil then rule.unsupported = true else rule.byday[#rule.byday + 1] = weekday end
            end
        elseif key ~= "WKST" then
            rule.unsupported = true
        end
    end
    if rule.byday and rule.freq ~= "WEEKLY" then rule.unsupported = true end
    if rule.freq ~= "DAILY" and rule.freq ~= "WEEKLY" and rule.freq ~= "MONTHLY" and rule.freq ~= "YEARLY" then
        rule.unsupported = true
    end
    return rule
end

local function parse_calendar(text)
    local events = {}
    text = text:gsub("\r\n", "\n"):gsub("\r", "\n"):gsub("\n[ \t]", "")
    local event = nil
    local nested = 0
    for line in text:gmatch("[^\n]+") do
        local name, params, value = line:match("^([%w%-]+)([^:]*):(.*)$")
        if name then
            name = name:upper()
            if name == "BEGIN" then
                if value:upper() == "VEVENT" and not event then
                    event = { exdates = {} }
                elseif event then
                    nested = nested + 1
                end
            elseif name == "END" then
                if event and nested > 0 then
                    nested = nested - 1
                elseif event and value:upper() == "VEVENT" then
                    if event.start and not event.override and not event.cancelled then
                        events[#events + 1] = event
                    end
                    event = nil
                end
            elseif event and nested == 0 then
                if name == "DTSTART" then
                    event.start = parse_time(value, params)
                elseif name == "DTEND" then
                    event.finish = parse_time(value, params)
                elseif name == "DURATION" then
                    event.duration = parse_duration(value)
                elseif name == "SUMMARY" then
                    event.title = unescape(value)
                elseif name == "LOCATION" then
                    event.location = unescape(value)
                elseif name == "UID" then
                    event.uid = value
                elseif name == "RRULE" then
                    event.rule = parse_rule(value)
                elseif name == "RECURRENCE-ID" then
                    event.override = true
                elseif name == "STATUS" then
                    event.cancelled = value:upper() == "CANCELLED"
                elseif name == "EXDATE" then
                    for part in value:gmatch("[^,]+") do
                        local excluded = parse_time(part, params)
                        if excluded then
                            event.exdates[#event.exdates + 1] = instant_of(excluded.days, excluded.seconds, excluded.utc)
                        end
                    end
                end
            end
        end
    end
    return events
end

-- Calls `visit(days)` for each occurrence day in order until it returns
-- false. `from_days` lets an unbounded rule skip the years before the window.
local function each_occurrence(event, from_days, visit)
    local start = event.start
    local rule = event.rule
    if not rule or rule.unsupported then
        visit(start.days)
        return
    end
    local limit = rule.until_time
        and instant_of(rule.until_time.days, rule.until_time.date and DAY - 1 or rule.until_time.seconds, rule.until_time.utc)
    local emitted = 0
    local steps = 0
    local function emit(days)
        if limit and instant_of(days, start.seconds, start.utc) > limit then return false end
        emitted = emitted + 1
        if visit(days) == false then return false end
        return not (rule.count and rule.count > 0 and emitted >= rule.count)
    end
    local counted = rule.count and rule.count > 0

    if rule.freq == "DAILY" or (rule.freq == "WEEKLY" and not rule.byday) then
        local period = rule.interval * (rule.freq == "DAILY" and 1 or 7)
        local index = 0
        if not counted and from_days > start.days then
            index = math.floor((from_days - start.days) / period)
        end
        while steps < MAX_OCCURRENCE_STEPS do
            steps = steps + 1
            if not emit(start.days + index * period) then return end
            index = index + 1
        end
    elseif rule.freq == "WEEKLY" then
        -- Weeks run Monday to Sunday (the RFC 5545 default WKST).
        local monday = start.days - ((start.days + 3) % 7)
        local order = {}
        for _, weekday in ipairs(rule.byday) do order[#order + 1] = (weekday + 6) % 7 end
        table.sort(order)
        local period = rule.interval * 7
        local index = 0
        if not counted and from_days > monday then
            index = math.floor((from_days - monday) / period)
        end
        while steps < MAX_OCCURRENCE_STEPS do
            steps = steps + 1
            for _, slot in ipairs(order) do
                local days = monday + index * period + slot
                if days >= start.days and not emit(days) then return end
            end
            index = index + 1
        end
    else
        local year, month, day = civil_from_days(start.days)
        local step = rule.interval * (rule.freq == "YEARLY" and 12 or 1)
        local index = 0
        while steps < MAX_OCCURRENCE_STEPS do
            steps = steps + 1
            local months = (month - 1) + index * step
            local target_year = year + math.floor(months / 12)
            local target_month = months % 12 + 1
            -- A day the month lacks (the 31st, 29 February) has no occurrence.
            if day <= days_in_month(target_year, target_month) then
                if not emit(days_from_civil(target_year, target_month, day)) then return end
            end
            index = index + 1
        end
    end
end

local function length_of(event)
    local start = event.start
    local begins = instant_of(start.days, start.seconds, start.utc)
    if event.finish then
        return math.max(0, instant_of(event.finish.days, event.finish.seconds, event.finish.utc) - begins)
    end
    if event.duration then return math.max(0, event.duration) end
    return start.date and DAY or 0
end

local function occurrences(now, horizon)
    local found = {}
    for _, calendar in ipairs(calendars) do
        for _, event in ipairs(calendar.events) do
            local start = event.start
            local length = length_of(event)
            local excluded = {}
            for _, instant in ipairs(event.exdates) do excluded[instant] = true end
            local from_days = math.floor((now - length) / DAY) - 1
            each_occurrence(event, from_days, function(days)
                local begins = instant_of(days, start.seconds, start.utc)
                if begins >= horizon then return false end
                local ends = begins + length
                if start.date then
                    ends = instant_of(days + math.max(1, math.floor(length / DAY + 0.5)), 0, false)
                end
                local live = ends > now or (ends == begins and begins >= now)
                if live and not excluded[begins] then
                    found[#found + 1] = {
                        id = (event.uid or event.title or "event") .. "@" .. tostring(begins),
                        title = event.title or "",
                        location = event.location or "",
                        start = begins,
                        finish = ends,
                        all_day = start.date,
                        calendar = calendar.name,
                    }
                end
                return true
            end)
        end
    end
    table.sort(found, function(a, b)
        if a.start ~= b.start then return a.start < b.start end
        if a.title ~= b.title then return a.title < b.title end
        return a.id < b.id
    end)
    local events = {}
    for index = 1, math.min(#found, MAX_EVENTS) do events[index] = found[index] end
    return events
end

local function directory_argument()
    local value = settings().directory
    return type(value) == "string" and value ~= "" and value or "-"
end

local function refresh(force)
    local listed = mesh.exec("sh", { "-c", READ, "sh", "list", directory_argument() })
    if not listed.success then
        if listed.code == MISSING_DIRECTORY or not state.available then
            listing, calendars = nil, {}
            state = { available = false, source = "", upcoming = {} }
        end
        return
    end
    local source = (listed.stdout or ""):match("^([^\n]*)") or ""
    if force or listed.stdout ~= listing then
        local read = mesh.exec("sh", { "-c", READ, "sh", "read", directory_argument() })
        if not read.success then return end
        local parsed = {}
        for path, text in (read.stdout or ""):gmatch("\30([^\n]*)\n([^\30]*)") do
            parsed[#parsed + 1] = {
                name = (path:match("([^/]+)$") or path):gsub("%.[iI][cC][sS]$", ""),
                events = parse_calendar(text),
            }
        end
        calendars = parsed
        listing = listed.stdout
    end
    local now = os.time()
    local days_ahead = math.max(1, math.min(366, math.floor(tonumber(settings().days_ahead) or 30)))
    state = { available = true, source = source, upcoming = occurrences(now, now + days_ahead * DAY) }
end

function start(self)
    mesh.service.set_poll_interval(POLL_MS)
    if mesh.service.has_consumers() then refresh(false) end
end

function on_poll(self)
    if mesh.service.has_consumers() then refresh(false) end
end

function on_command_refresh(self)
    refresh(true)
    return { ok = true }
end

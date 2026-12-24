-- Upcoming events from the `.ics` files of one local directory.
--
-- Times follow RFC 5545. A TZID is resolved through the VTIMEZONE of the same
-- file, which the format requires; the host's zone database is not read. An
-- event whose zone has no usable definition is published as an all-day event on
-- its written date with the written time and zone in its title, because no
-- instant is known for it.
--
-- Repeats: DAILY, WEEKLY, MONTHLY and YEARLY with INTERVAL, COUNT, UNTIL, WKST,
-- BYMONTH, BYMONTHDAY, BYDAY and BYSETPOS, plus RDATE and EXDATE. A rule with
-- any other part leaves only the first occurrence. A RECURRENCE-ID event
-- replaces the occurrence it names; RANGE=THISANDFUTURE ends the series there.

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
local MAX_FILES = 32
-- READ prints every file at once. What a command returns to a suspended
-- callback, and a published snapshot, may each encode to 64 KiB of JSON.
local MAX_READ_BYTES = 64000
local MAX_STATE_BYTES = 60000
local EVENT_FIELD_BYTES = 170
local MAX_EVENTS = 200
local MAX_TEXT_LENGTH = 300
local MAX_RULE_PERIODS = 20000
local MAX_TOTAL_PERIODS = 200000
-- Kept well above MAX_EVENTS so the list is sorted and cut rarely.
local MAX_COLLECTED = 1000
local MAX_RULE_LENGTH = 2000
local MAX_ZONE_CHANGES = 1000
local MAX_SAME_UID = 50
-- A callback may use 50 ms of CPU time before the host stops it, counted anew
-- after each suspension.
local WORK_PER_TURN = 1500
local DAY = 86400
local WEEKDAYS = { SU = 0, MO = 1, TU = 2, WE = 3, TH = 4, FR = 5, SA = 6 }
local UTC = { utc = true }
local UTC_NAMES = {
    ["UTC"] = true, ["GMT"] = true, ["Z"] = true, ["Etc/UTC"] = true, ["Etc/GMT"] = true,
    ["Etc/UCT"] = true, ["Etc/Zulu"] = true,
}

state = { available = false, source = "", upcoming = {} }

local listing = nil
local calendars = {}
local work = 0
local refreshing = false
local requested = nil

local function log_warn(message)
    mesh.log.warn("[ics-calendar] " .. message)
end

local function settings()
    local ok, value = pcall(mesh.config)
    return ok and type(value) == "table" and value or {}
end

local function spend(units)
    work += units
    if work >= WORK_PER_TURN then
        work = 0
        task.sleep(0)
    end
end

-- Whole characters only: a cut inside one leaves text no snapshot can carry.
local function shorten(text, limit)
    if #text <= limit then return text end
    while limit > 0 do
        local next_byte = string.byte(text, limit + 1)
        if next_byte < 0x80 or next_byte >= 0xC0 then break end
        limit -= 1
    end
    return string.sub(text, 1, limit)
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
    if not parts then return 0 end
    local wall = days_from_civil(parts.year, parts.month, parts.day) * DAY + parts.hour * 3600 + parts.min * 60 + parts.sec
    return wall - instant
end

local function parse_time(value, params)
    local year, month, day, rest = value:match("^(%d%d%d%d)(%d%d)(%d%d)(.*)$")
    if not year then return nil end
    year, month, day = tonumber(year), tonumber(month), tonumber(day)
    if month < 1 or month > 12 or day < 1 or day > days_in_month(year, month) then return nil end
    local days = days_from_civil(year, month, day)
    if rest == "" or params.VALUE == "DATE" then
        return { days = days, seconds = 0, date = true }
    end
    local hour, minute, second, zone = rest:match("^T(%d%d)(%d%d)(%d%d)(Z?)$")
    hour, minute, second = tonumber(hour), tonumber(minute), tonumber(second)
    if not hour or hour > 23 or minute > 59 or second > 60 then return nil end
    return {
        days = days,
        seconds = hour * 3600 + minute * 60 + second,
        date = false,
        utc = zone == "Z",
        tzid = params.TZID,
    }
end

-- Weeks and days of a duration follow the clock, the rest is exact.
local function parse_duration(value)
    local sign, body = value:match("^([+-]?)P(.+)$")
    if not body or sign == "-" then return nil end
    local days, seconds = 0, 0
    local date_part, time_part = body:match("^([^T]*)T?(.*)$")
    for amount, unit in date_part:gmatch("(%d%d?%d?%d?%d?)([WD])") do
        days += tonumber(amount) * (unit == "W" and 7 or 1)
    end
    for amount, unit in time_part:gmatch("(%d%d?%d?%d?%d?%d?%d?%d?)([HMS])") do
        seconds += tonumber(amount) * (unit == "H" and 3600 or unit == "M" and 60 or 1)
    end
    return { days = days, seconds = seconds }
end

local function parse_offset(value)
    local sign, hours, minutes, seconds = value:match("^([+-])(%d%d)(%d%d)(%d?%d?)$")
    if not sign then return nil end
    local total = tonumber(hours) * 3600 + tonumber(minutes) * 60 + (tonumber(seconds) or 0)
    return sign == "-" and -total or total
end

local function unescape(value)
    local text = shorten(value, 8 * MAX_TEXT_LENGTH):gsub("\\([nN,;\\])", function(code)
        if code == "n" or code == "N" then return " " end
        return code
    end)
    text = text:gsub("[%s%c]+", " "):gsub("^ ", ""):gsub(" $", "")
    return shorten(text, MAX_TEXT_LENGTH)
end

-- Whole numbers of a comma list within `limit` of zero, zero excluded, or nil
-- when one is not or there are more than any real rule has.
local function number_list(part, limit)
    local list = {}
    for item in part:gmatch("[^,]+") do
        local number = item:match("^[+-]?%d%d?%d?$") and tonumber((item:gsub("^%+", "")))
        if not number or number == 0 or math.abs(number) > limit or #list >= 62 then return nil end
        list[#list + 1] = number
    end
    return #list > 0 and list or nil
end

local function weekday_list(part)
    local list = {}
    for item in part:upper():gmatch("[^,]+") do
        local ordinal, code = item:match("^([+-]?%d?%d?)(%u%u)$")
        local weekday = code and WEEKDAYS[code]
        local position = ordinal ~= "" and tonumber(((ordinal or ""):gsub("^%+", ""))) or nil
        if not weekday or (ordinal ~= "" and (not position or position == 0)) or #list >= 62 then return nil end
        list[#list + 1] = { weekday = weekday, position = position }
        if position then list.positioned = true end
    end
    return #list > 0 and list or nil
end

local function whole(part)
    local number = part:match("^%d%d?%d?%d?%d?$") and tonumber(part)
    return number and number > 0 and number or nil
end

local function parse_rule(value)
    local rule = { interval = 1, wkst = 1 }
    if #value > MAX_RULE_LENGTH then
        rule.unsupported = true
        return rule
    end
    local function accept(name, parsed)
        if parsed == nil then rule.unsupported = true end
        rule[name] = parsed
    end
    for name, part in value:gmatch("([^=;]+)=([^;]*)") do
        local key = name:upper()
        if key == "FREQ" then
            rule.freq = part:upper()
        elseif key == "INTERVAL" then
            accept("interval", whole(part))
        elseif key == "COUNT" then
            accept("count", whole(part))
        elseif key == "UNTIL" then
            accept("until_time", parse_time(part, {}))
        elseif key == "WKST" then
            accept("wkst", WEEKDAYS[part:upper()])
        elseif key == "BYDAY" then
            accept("byday", weekday_list(part))
        elseif key == "BYMONTHDAY" then
            accept("bymonthday", number_list(part, 31))
        elseif key == "BYMONTH" then
            local months = number_list(part, 12)
            accept("bymonth", months)
            for _, month in ipairs(months or {}) do
                if month < 0 then rule.unsupported = true end
            end
        elseif key == "BYSETPOS" then
            accept("bysetpos", number_list(part, 366))
        else
            rule.unsupported = true
        end
    end
    local freq = rule.freq
    if freq ~= "DAILY" and freq ~= "WEEKLY" and freq ~= "MONTHLY" and freq ~= "YEARLY" then
        rule.unsupported = true
    end
    -- Combinations RFC 5545 gives no meaning.
    if rule.byday and rule.byday.positioned and (freq == "DAILY" or freq == "WEEKLY") then rule.unsupported = true end
    if rule.bymonthday and freq == "WEEKLY" then rule.unsupported = true end
    if rule.bysetpos and not (rule.byday or rule.bymonthday or rule.bymonth) then rule.unsupported = true end
    local examined = rule.byday and (freq == "YEARLY" and 366 or freq == "MONTHLY" and 31 or 7) * #rule.byday or 0
    rule.cost = 2 + examined / 20
    if rule.bymonth then
        rule.months = {}
        for _, month in ipairs(rule.bymonth) do rule.months[month] = true end
    end
    return rule
end

-- Whether a day is one of BYDAY. `first` and `count` are the first day and the
-- length of the month or year a position such as -1FR counts in; without them
-- positions are ignored.
local function on_weekday(byday, days, first, count)
    local weekday = (days + 4) % 7
    for _, entry in ipairs(byday) do
        if entry.weekday == weekday then
            if not entry.position or not first then return true end
            local index = days - first
            if entry.position > 0 then
                if math.floor(index / 7) + 1 == entry.position then return true end
            elseif math.floor((count - 1 - index) / 7) + 1 == -entry.position then
                return true
            end
        end
    end
    return false
end

local function add_month(rule, year, month, start_day, found)
    local first = days_from_civil(year, month, 1)
    local count = days_in_month(year, month)
    if rule.bymonthday then
        for _, number in ipairs(rule.bymonthday) do
            local day = number > 0 and number or count + 1 + number
            local days = first + day - 1
            if day >= 1 and day <= count and (not rule.byday or on_weekday(rule.byday, days)) then
                found[#found + 1] = days
            end
        end
    elseif rule.byday then
        for days = first, first + count - 1 do
            if on_weekday(rule.byday, days, first, count) then found[#found + 1] = days end
        end
    elseif start_day <= count then
        -- A day the month lacks (the 31st, 29 February) has no occurrence.
        found[#found + 1] = first + start_day - 1
    end
end

-- The occurrence days of one period of a rule in order; `index` counts periods
-- from the one that holds the start. Days before the start are included.
local function period_days(rule, start_days, index)
    local found = {}
    if rule.freq == "DAILY" then
        local days = start_days + index * rule.interval
        local year, month, day = civil_from_days(days)
        local matches = (not rule.months or rule.months[month]) and (not rule.byday or on_weekday(rule.byday, days))
        if matches and rule.bymonthday then
            matches = false
            for _, number in ipairs(rule.bymonthday) do
                if number == day or number + days_in_month(year, month) + 1 == day then matches = true end
            end
        end
        if matches then found[1] = days end
    elseif rule.freq == "WEEKLY" then
        local week = start_days - (start_days + 4 - rule.wkst) % 7 + index * rule.interval * 7
        for days = week, week + 6 do
            local matches = days % 7 == start_days % 7
            if rule.byday then matches = on_weekday(rule.byday, days) end
            if matches and rule.months then
                local _, month = civil_from_days(days)
                matches = rule.months[month] == true
            end
            if matches then found[#found + 1] = days end
        end
    else
        local year, month, day = civil_from_days(start_days)
        if rule.freq == "MONTHLY" then
            local months = month - 1 + index * rule.interval
            year, month = year + math.floor(months / 12), months % 12 + 1
            if not rule.months or rule.months[month] then add_month(rule, year, month, day, found) end
        else
            year += index * rule.interval
            if rule.months or rule.bymonthday then
                for each = 1, 12 do
                    if not rule.months or rule.months[each] then add_month(rule, year, each, day, found) end
                end
            elseif rule.byday then
                local first = days_from_civil(year, 1, 1)
                local count = days_from_civil(year + 1, 1, 1) - first
                for days = first, first + count - 1 do
                    if on_weekday(rule.byday, days, first, count) then found[#found + 1] = days end
                end
            else
                add_month(rule, year, month, day, found)
            end
        end
    end
    if #found > 1 then
        table.sort(found)
        local unique = {}
        for _, days in ipairs(found) do
            if days ~= unique[#unique] then unique[#unique + 1] = days end
        end
        found = unique
    end
    if rule.bysetpos then
        local kept = {}
        for position, days in ipairs(found) do
            for _, wanted in ipairs(rule.bysetpos) do
                if wanted == position or wanted + #found + 1 == position then
                    kept[#kept + 1] = days
                    break
                end
            end
        end
        found = kept
    end
    return found
end

-- No occurrence of a period is before this day.
local function period_start(rule, start_days, index)
    local passed = index * rule.interval
    if rule.freq == "DAILY" then return start_days + passed end
    if rule.freq == "WEEKLY" then return start_days - 6 + passed * 7 end
    local year, month = civil_from_days(start_days)
    if rule.freq == "YEARLY" then return days_from_civil(year + passed, 1, 1) end
    local months = month - 1 + passed
    return days_from_civil(year + math.floor(months / 12), months % 12 + 1, 1)
end

-- The period that holds `days`, or one shortly before it.
local function period_index(rule, start_days, days)
    if days <= start_days then return 0 end
    local passed
    if rule.freq == "DAILY" then
        passed = days - start_days
    elseif rule.freq == "WEEKLY" then
        passed = math.floor((days - start_days) / 7)
    else
        local from_year, from_month = civil_from_days(start_days)
        local year, month = civil_from_days(days)
        passed = rule.freq == "YEARLY" and year - from_year or (year - from_year) * 12 + month - from_month
    end
    return math.floor(passed / rule.interval)
end

-- The last instant at or before `instant` at which an observance took effect.
local function latest_onset(observance, instant)
    local start, rule = observance.start, observance.rule
    local best = nil
    local function consider(days, seconds, utc)
        local onset = days * DAY + seconds - (utc and 0 or observance.from)
        if onset <= instant and (not best or onset > best) then best = onset end
    end
    consider(start.days, start.seconds, start.utc)
    for _, extra in ipairs(observance.rdates) do consider(extra.days, extra.seconds, extra.utc) end
    if not rule or not best then return best end
    local last_day = math.floor(instant / DAY) + 1
    local limit = nil
    if rule.until_time then
        local ending = rule.until_time
        limit = ending.days * DAY + (ending.date and DAY - 1 or ending.seconds)
        if not ending.utc then limit -= observance.from end
        last_day = math.min(last_day, ending.days + 1)
    end
    local index = period_index(rule, start.days, last_day)
    for period = index, math.max(0, index - 2), -1 do
        local days = observance.periods[period]
        if not days then
            days = period_days(rule, start.days, period)
            observance.periods[period] = days
        end
        for _, day in ipairs(days) do
            local onset = day * DAY + start.seconds - (start.utc and 0 or observance.from)
            if day >= start.days and (not limit or onset <= limit) then consider(day, start.seconds, start.utc) end
        end
    end
    return best
end

-- Seconds east of UTC at `instant`; no zone is the host's local one.
local function offset_at(zone, instant)
    if not zone then return local_offset(instant) end
    if not zone.observances then return 0 end
    local newest, offset = nil, zone.observances[1].from
    for _, observance in ipairs(zone.observances) do
        local onset = latest_onset(observance, instant)
        if onset and (not newest or onset > newest) then newest, offset = onset, observance.to end
    end
    return offset
end

-- The instant at which a zone's clock shows this wall time. As in RFC 5545, a
-- time the clock shows twice is the first one, and a time it skips is read
-- with the offset in force before the change.
local function instant_of(zone, days, seconds)
    local wall = days * DAY + seconds
    if zone and not zone.observances then return wall end
    local before = offset_at(zone, wall - DAY)
    local after = offset_at(zone, wall + DAY)
    spend(4 + (zone and zone.changes or 0) / 10)
    if before == after or offset_at(zone, wall - before) == before then return wall - before end
    if offset_at(zone, wall - after) == after then return wall - after end
    return wall - before
end

-- Name, parameters and value of a content line. A parameter value in quotes
-- may hold a colon. Patterns that could rescan a long line are avoided: a
-- pattern match is one step to the host's CPU limit however long it takes.
local function split_line(line)
    local _, name_end = line:find("^[%w%-]+")
    if not name_end or name_end > 64 then return nil end
    local name = line:sub(1, name_end):upper()
    if line:byte(name_end + 1) == 58 then return name, {}, line:sub(name_end + 2) end
    local head = line:sub(name_end + 1, name_end + 1024)
    local at, separator = 1, nil
    while not separator do
        local mark = head:find('[":]', at)
        if not mark then return nil end
        if head:byte(mark) == 58 then
            separator = mark
        else
            local closing = head:find('"', mark + 1, true)
            if not closing then return nil end
            at = closing + 1
        end
    end
    local params = {}
    for key, value in head:sub(1, separator - 1):gmatch(";([%w%-]+)=([^;]*)") do
        key = key:upper()
        params[key] = key == "TZID" and value:gsub('"', "") or value:upper()
    end
    return name, params, line:sub(name_end + separator + 1)
end

-- Appends each date or date-time of an EXDATE or RDATE value; a period counts
-- by its start.
local function add_times(list, value, params)
    for part in value:gmatch("[^,]+") do
        local parsed = parse_time(part:match("^[^/]*"), params)
        if parsed then list[#list + 1] = parsed end
        spend(1)
    end
end

-- A VTIMEZONE as { name, observances }, or nil when part of it cannot be used.
local function finish_zone(zone)
    zone.changes = #zone.observances
    if zone.changes == 0 then return nil end
    for _, observance in ipairs(zone.observances) do
        local rule = observance.rule
        if not observance.start or not observance.from or not observance.to then return nil end
        if rule and (rule.unsupported or rule.freq ~= "YEARLY" or rule.count) then return nil end
        zone.changes += #observance.rdates
    end
    if zone.changes > MAX_ZONE_CHANGES then return nil end
    table.sort(zone.observances, function(a, b)
        return a.start.days * DAY + a.start.seconds < b.start.days * DAY + b.start.seconds
    end)
    return zone
end

local function parse_components(text)
    local events, zones = {}, {}
    text = text:gsub("\r\n", "\n"):gsub("\r", "\n"):gsub("\n[ \t]", "")
    local event, zone, observance = nil, nil, nil
    local nested = 0
    for line in text:gmatch("[^\n]+") do
        spend(1)
        local name, params, value = split_line(line)
        if not name then
            continue
        elseif name == "BEGIN" then
            local kind = value:upper()
            if event then
                nested += 1
            elseif zone then
                if kind == "STANDARD" or kind == "DAYLIGHT" then
                    observance = { rdates = {}, periods = {} }
                end
            elseif kind == "VEVENT" then
                event = { exdates = {}, rdates = {}, sequence = 0 }
            elseif kind == "VTIMEZONE" then
                zone = { observances = {} }
            end
        elseif name == "END" then
            local kind = value:upper()
            if event and nested > 0 then
                nested -= 1
            elseif event and kind == "VEVENT" then
                if event.start then events[#events + 1] = event end
                event = nil
            elseif zone and kind == "VTIMEZONE" then
                if zone.name then zones[zone.name] = finish_zone(zone) end
                zone, observance = nil, nil
            elseif observance and (kind == "STANDARD" or kind == "DAYLIGHT") then
                zone.observances[#zone.observances + 1] = observance
                observance = nil
            end
        elseif observance then
            if name == "DTSTART" then
                observance.start = parse_time(value, {})
            elseif name == "TZOFFSETFROM" then
                observance.from = parse_offset(value)
            elseif name == "TZOFFSETTO" then
                observance.to = parse_offset(value)
            elseif name == "RRULE" then
                observance.rule = parse_rule(value)
            elseif name == "RDATE" then
                add_times(observance.rdates, value, {})
            end
        elseif zone then
            if name == "TZID" then zone.name = value end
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
            elseif name == "SEQUENCE" then
                event.sequence = tonumber(value) or 0
            elseif name == "RRULE" then
                event.rule = parse_rule(value)
            elseif name == "EXRULE" then
                event.exrule = true
            elseif name == "RECURRENCE-ID" then
                event.override = true
                event.replaces = parse_time(value, params)
                event.onwards = params.RANGE == "THISANDFUTURE"
            elseif name == "STATUS" then
                event.cancelled = value:upper() == "CANCELLED"
            elseif name == "EXDATE" then
                add_times(event.exdates, value, params)
            elseif name == "RDATE" then
                add_times(event.rdates, value, params)
            end
        end
    end
    return events, zones
end

-- Marks `time` as leaving out an occurrence of the event, by instant or, when
-- either side is a date, by the day in the event's zone.
local function leave_out(event, time)
    if not time then return end
    if time.date or event.start.date then
        event.left_out_days[time.days] = true
    else
        event.left_out[instant_of(time.zone, time.days, time.seconds)] = true
    end
end

-- The events of one file, with zones resolved and each changed occurrence
-- taken out of its series.
local function parse_calendar(text)
    local parsed, zones = parse_components(text)
    -- `fallback` is the zone of a time written without one: the event's own for
    -- the times that name its occurrences.
    local function resolve(time, fallback)
        if not time or time.date then return end
        if time.utc then
            time.zone = UTC
        elseif not time.tzid then
            time.zone = fallback
        else
            local zone = zones[time.tzid] or (UTC_NAMES[time.tzid] and UTC)
            if not zone then
                zone = { unknown = true, name = time.tzid }
                zones[time.tzid] = zone
            end
            time.zone = zone
        end
    end
    local masters, changes = {}, {}
    local events = {}
    for _, event in ipairs(parsed) do
        spend(1)
        local start = event.start
        resolve(start, nil)
        resolve(event.finish, nil)
        resolve(event.replaces, start.zone)
        for _, list in ipairs({ event.exdates, event.rdates }) do
            for _, time in ipairs(list) do resolve(time, start.zone) end
            spend(#list / 4)
        end
        if event.rule then
            resolve(event.rule.until_time, start.zone)
            if event.exrule then event.rule.unsupported = true end
        end
        event.left_out, event.left_out_days = {}, {}
        for _, time in ipairs(event.exdates) do leave_out(event, time) end
        if event.override then
            event.rule, event.rdates = nil, {}
            local uid = event.uid or ""
            local by_time = changes[uid] or {}
            changes[uid] = by_time
            local replaced = event.replaces
            local key = replaced and instant_of(replaced.zone, replaced.days, replaced.seconds) or event
            if not by_time[key] or by_time[key].sequence <= event.sequence then by_time[key] = event end
        else
            events[#events + 1] = event
            if event.uid then
                masters[event.uid] = masters[event.uid] or {}
                if #masters[event.uid] < MAX_SAME_UID then table.insert(masters[event.uid], event) end
            end
        end
    end
    local kept = {}
    for _, event in ipairs(events) do
        if not event.cancelled then kept[#kept + 1] = event end
    end
    for uid, by_time in changes do
        local series = masters[uid] or {}
        local series_cancelled = false
        for _, master in ipairs(series) do series_cancelled = series_cancelled or master.cancelled end
        for _, change in by_time do
            local replaced = change.replaces
            for _, master in ipairs(series) do
                spend(1)
                leave_out(master, replaced)
                if change.onwards and replaced then
                    local from = instant_of(replaced.zone, replaced.days, replaced.seconds)
                    master.ends_before = math.min(master.ends_before or from, from)
                end
            end
            if not change.cancelled and not series_cancelled then kept[#kept + 1] = change end
        end
    end
    return kept
end

-- Calls `visit(days, seconds, zone)` for the occurrences between two days, in
-- order until it returns false, then for each RDATE. Returns the number of
-- periods looked at, at most `allowed`.
local function each_occurrence(event, from_days, to_days, allowed, visit)
    local start, rule = event.start, event.rule
    local periods = 0
    if not rule or rule.unsupported then
        visit(start.days, start.seconds, start.zone)
    else
        local limit = nil
        local ending = rule.until_time
        if ending then
            limit = instant_of(ending.date and start.zone or ending.zone, ending.days, ending.date and DAY - 1 or ending.seconds)
        end
        local emitted = 0
        -- False once the series ends or `visit` has seen enough.
        local function emit(days)
            -- No clock is two days from UTC, so only days near the limit need
            -- their exact instant.
            if limit and days * DAY > limit - 2 * DAY and instant_of(start.zone, days, start.seconds) > limit then
                return false
            end
            emitted += 1
            if days >= from_days and visit(days, start.seconds, start.zone) == false then return false end
            return not rule.count or emitted < rule.count
        end
        -- A counted series is counted from its start.
        local index = rule.count and 0 or period_index(rule, start.days, from_days)
        local going = true
        while going and periods < allowed and period_start(rule, start.days, index) <= to_days do
            periods += 1
            spend(rule.cost)
            for _, days in ipairs(period_days(rule, start.days, index)) do
                if days >= start.days and not emit(days) then
                    going = false
                    break
                end
            end
            index += 1
        end
    end
    for _, extra in ipairs(event.rdates) do
        spend(1)
        if extra.days >= from_days and extra.days <= to_days then
            if extra.date then
                visit(extra.days, start.seconds, start.zone)
            else
                visit(extra.days, extra.seconds, extra.zone)
            end
        end
    end
    return periods
end

-- How long an event lasts: whole days that follow the clock, then seconds.
local function length_of(event)
    local start, finish, duration = event.start, event.finish, event.duration
    if start.date then
        local days = finish and finish.days - start.days or duration and duration.days or 1
        return math.max(1, days), 0
    end
    if finish then
        local seconds = instant_of(finish.zone, finish.days, finish.seconds) - instant_of(start.zone, start.days, start.seconds)
        return 0, math.max(0, seconds)
    end
    if duration then return duration.days, duration.seconds end
    return 0, 0
end

local function by_start(a, b)
    if a.start ~= b.start then return a.start < b.start end
    if a.title ~= b.title then return a.title < b.title end
    return a.id < b.id
end

local function occurrences(now, horizon)
    local found = {}
    local remaining = MAX_TOTAL_PERIODS

    -- Later starts than the last one kept can no longer be published.
    local function cut()
        table.sort(found, by_start)
        if #found <= MAX_EVENTS then return end
        for index = #found, MAX_EVENTS + 1, -1 do found[index] = nil end
        horizon = found[MAX_EVENTS].start + 1
    end

    for _, calendar in ipairs(calendars) do
        for _, event in ipairs(calendar.events) do
            local start = event.start
            local length_days, length_seconds = length_of(event)
            local name = shorten(((event.uid or event.title or "event"):gsub("%c", " ")), MAX_TEXT_LENGTH)
            local from_days = math.floor((now - length_seconds) / DAY) - length_days - 2
            local seen = {}
            local function visit(days, seconds, zone)
                local begins = instant_of(zone, days, seconds)
                if event.ends_before and begins >= event.ends_before then return false end
                if seen[begins] or event.left_out[begins] or event.left_out_days[days] then return true end
                seen[begins] = true
                local title = event.title or ""
                local all_day = start.date
                local ends
                if zone and zone.unknown then
                    local last = math.floor((seconds + length_seconds - 1) / DAY)
                    local written = string.format("(%02d:%02d %s)", math.floor(seconds / 3600), math.floor(seconds / 60) % 60,
                        shorten(zone.name, 60))
                    title = title == "" and written or title .. " " .. written
                    all_day = true
                    begins = instant_of(nil, days, 0)
                    ends = instant_of(nil, days + length_days + math.max(0, last) + 1, 0)
                elseif length_days > 0 then
                    ends = instant_of(zone, days + length_days, seconds) + length_seconds
                else
                    ends = begins + length_seconds
                end
                if begins >= horizon then return false end
                if ends > now or (ends == begins and begins >= now) then
                    found[#found + 1] = {
                        id = name .. "@" .. tostring(begins),
                        title = title,
                        location = event.location or "",
                        start = begins,
                        finish = ends,
                        all_day = all_day,
                        calendar = calendar.name,
                    }
                    if #found >= MAX_COLLECTED then cut() end
                end
                return true
            end
            spend(2)
            remaining -= each_occurrence(event, from_days, math.floor(horizon / DAY) + 2,
                math.min(MAX_RULE_PERIODS, remaining), visit)
        end
    end
    cut()
    -- The same event may be in two files; lists are keyed by id.
    local used = {}
    local bytes = 0
    for index, event in ipairs(found) do
        bytes += EVENT_FIELD_BYTES
        for _, text in ipairs({ event.id, event.title, event.location, event.calendar }) do
            local _, escaped = text:gsub('["\\]', "")
            bytes += #text + escaped
        end
        if bytes > MAX_STATE_BYTES then
            return table.move(found, 1, index - 1, 1, {})
        end
        local count = (used[event.id] or 0) + 1
        used[event.id] = count
        if count > 1 then event.id ..= "#" .. count end
    end
    return found
end

local function directory_argument()
    local value = settings().directory
    return type(value) == "string" and value ~= "" and value or "-"
end

-- The files READ will print, in its order, as { path, size }, and the number
-- of further ones it leaves out.
local function listed_files(text)
    local files = {}
    for line in text:gmatch("[^\n]+") do
        local size, path = line:match("^(%d+):[%d%.]+:(/.*)$")
        if size then files[#files + 1] = { path = path, size = tonumber(size) } end
        spend(1)
    end
    table.sort(files, function(a, b) return a.path < b.path end)
    local extra = math.max(0, #files - MAX_FILES)
    for index = #files, MAX_FILES + 1, -1 do files[index] = nil end
    return files, extra
end

-- Runs READ; output over the host's limit raises, which counts as a failure.
local function run_read(action)
    local ok, result = pcall(mesh.exec, "sh", { "-c", READ, "sh", action, directory_argument() })
    if ok then return result end
    return { success = false, stderr = tostring(result) }
end

local function read_files(files)
    local result = run_read("read")
    if not result.success then
        log_warn("reading the calendar files failed: " .. (result.stderr or "unknown error"))
        return nil
    end
    local output = result.stdout or ""
    local parsed = {}
    local at = 1
    -- Files are found by the paths already listed, so a record separator inside
    -- one cannot start another.
    local bounds = {}
    for _, file in ipairs(files) do
        local first, last = output:find("\30" .. file.path .. "\n", at, true)
        if first then
            bounds[#bounds + 1] = { file = file, first = first, last = last }
            at = last
        end
    end
    for index, bound in ipairs(bounds) do
        local following = bounds[index + 1]
        local name = (bound.file.path:match("([^/]+)$") or bound.file.path):gsub("%.[iI][cC][sS]$", ""):gsub("%c", " ")
        parsed[#parsed + 1] = {
            name = name,
            events = parse_calendar(output:sub(bound.last + 1, following and following.first - 1 or -1)),
        }
    end
    return parsed
end

local function reload(force)
    local listed = run_read("list")
    if not listed.success then
        if listed.code == MISSING_DIRECTORY or not state.available then
            listing, calendars = nil, {}
            state = { available = false, source = "", upcoming = {} }
        end
        return
    end
    local text = listed.stdout or ""
    if force or text ~= listing then
        local files, extra = listed_files(text)
        local total = 0
        for _, file in ipairs(files) do total += file.size end
        if total > MAX_READ_BYTES then
            if text ~= listing then log_warn("the calendar files hold more than 64 KB together and cannot be read") end
            listing, calendars = text, nil
        else
            if extra > 0 then log_warn(extra .. " calendar files beyond the first " .. MAX_FILES .. " are not read") end
            -- Events of files that changed since would be out of date.
            listing, calendars = text, read_files(files)
        end
    end
    if not calendars then
        state = { available = false, source = "", upcoming = {} }
        return
    end
    local now = os.time()
    local days_ahead = math.max(1, math.min(366, math.floor(tonumber(settings().days_ahead) or 30)))
    local upcoming = occurrences(now, now + days_ahead * DAY)
    state = { available = true, source = text:match("^([^\n]*)") or "", upcoming = upcoming }
end

-- Work suspends, so a command may arrive during a poll; it is then done after
-- that poll instead of beside it.
local function refresh(force)
    if refreshing then
        requested = requested or force
        return
    end
    refreshing = true
    local ok, failure
    repeat
        work = 0
        local again = requested
        requested = nil
        ok, failure = pcall(reload, force or again == true)
        force = false
    until not ok or requested == nil
    refreshing = false
    if not ok then error(failure, 0) end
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

-- Provider check: runs after the shared host mocks and the provider in one
-- chunk. The host's local zone is a stand-in for Europe/Bratislava.
local real_date, real_time = os.date, os.time
local now_value = 0
local sleeps = 0
local slept_at, longest = 0, 0
task = { sleep = function()
    sleeps += 1
    longest = math.max(longest, os.clock() - slept_at)
    slept_at = os.clock()
end }

local function utc(text)
    local year, month, day, hour, minute = text:match("^(%d+)-(%d+)-(%d+) (%d+):(%d+)$")
    return real_time({ year = tonumber(year), month = tonumber(month), day = tonumber(day), hour = tonumber(hour), min = tonumber(minute), sec = 0 })
end

local function last_sunday(year, month)
    local last = utc(string.format("%d-%d-31 01:00", year, month))
    return last - (real_date("!*t", last).wday - 1) * 86400
end

os = {
    clock = os.clock,
    time = function() return now_value end,
    date = function(_, instant)
        local year = real_date("!*t", instant).year
        local summer = instant >= last_sunday(year, 3) and instant < last_sunday(year, 10)
        return real_date("!*t", instant + (summer and 7200 or 3600))
    end,
}

local PRAGUE = [[
BEGIN:VTIMEZONE
TZID:Europe/Prague
BEGIN:DAYLIGHT
TZOFFSETFROM:+0100
TZOFFSETTO:+0200
DTSTART:19810329T020000
RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU
END:DAYLIGHT
BEGIN:STANDARD
TZOFFSETFROM:+0200
TZOFFSETTO:+0100
DTSTART:19961027T030000
RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU
END:STANDARD
END:VTIMEZONE
]]
local NEW_YORK = [[
BEGIN:VTIMEZONE
TZID:America/New_York
BEGIN:DAYLIGHT
DTSTART:19870405T020000
TZOFFSETFROM:-0500
TZOFFSETTO:-0400
RRULE:FREQ=YEARLY;BYMONTH=4;BYDAY=1SU;UNTIL=20060402T070000Z
END:DAYLIGHT
BEGIN:STANDARD
DTSTART:19671029T020000
TZOFFSETFROM:-0400
TZOFFSETTO:-0500
RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU;UNTIL=20061029T060000Z
END:STANDARD
BEGIN:DAYLIGHT
DTSTART:20070311T020000
TZOFFSETFROM:-0500
TZOFFSETTO:-0400
RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU
END:DAYLIGHT
BEGIN:STANDARD
DTSTART:20071104T020000
TZOFFSETFROM:-0400
TZOFFSETTO:-0500
RRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU
END:STANDARD
END:VTIMEZONE
]]

local function serve(files, sizes)
    on_exec = function(_, args)
        local listed, read = { "/cal" }, { "/cal\n" }
        for index, text in ipairs(files) do
            local path = "/cal/" .. string.char(96 + index) .. ".ics"
            listed[#listed + 1] = (sizes and sizes[index] or #text) .. ":1.5:" .. path
            read[#read + 1] = "\30" .. path .. "\n" .. text .. "\n"
        end
        return { success = true, stdout = args[4] == "list" and table.concat(listed, "\n") .. "\n" or table.concat(read) }
    end
end

local function events(now, body, days, files, sizes)
    serve(files or { "BEGIN:VCALENDAR\n" .. body .. "END:VCALENDAR\n" }, sizes)
    config_value = { days_ahead = days or 30 }
    now_value = utc(now)
    slept_at = os.clock()
    assert(on_command_refresh({}).ok)
    check_utf8(state)
    return state.upcoming
end

local function vevent(...)
    return "BEGIN:VEVENT\n" .. table.concat({ ... }, "\n") .. "\nEND:VEVENT\n"
end

local function starts(list)
    local out = {}
    for index, event in ipairs(list) do out[index] = real_date("!%Y-%m-%d %H:%M", event.start) end
    return table.concat(out, ", ")
end

-- Zones.
local list = events("2026-03-01 00:00", NEW_YORK .. vevent("UID:ny", "SUMMARY:Call",
    "DTSTART;TZID=America/New_York:20260302T090000", "DTEND;TZID=America/New_York:20260302T100000", "RRULE:FREQ=WEEKLY;COUNT=3"))
eq(starts(list), "2026-03-02 14:00, 2026-03-09 13:00, 2026-03-16 13:00", "a weekly call follows New York's clock change")
eq(list[1].finish - list[1].start, 3600)
eq(starts(events("2005-04-01 00:00", NEW_YORK .. vevent("DTSTART;TZID=America/New_York:20050402T090000", "RRULE:FREQ=DAILY;COUNT=2"))),
    "2005-04-02 14:00, 2005-04-03 13:00", "rules that ended still apply to their years")
eq(starts(events("2026-03-01 00:00", PRAGUE .. vevent('DTSTART;TZID="Europe/Prague":20260329T023000'))),
    "2026-03-29 01:30", "a skipped time uses the offset before the change")
eq(starts(events("2026-10-01 00:00", PRAGUE .. vevent("DTSTART;TZID=Europe/Prague:20261025T023000"))),
    "2026-10-25 00:30", "a repeated time is the first one")
eq(starts(events("2026-03-20 00:00", vevent("DTSTART:20260328T090000", "RRULE:FREQ=DAILY;COUNT=2"))),
    "2026-03-28 08:00, 2026-03-29 07:00", "a time without a zone is local")
eq(starts(events("2026-06-01 00:00", vevent("DTSTART;TZID=UTC:20260602T090000"))), "2026-06-02 09:00")
eq(starts(events("2026-06-01 00:00", vevent("DTSTART:20260602T090000Z"))), "2026-06-02 09:00")

list = events("2026-06-01 00:00", vevent("SUMMARY:Standup", "DTSTART;TZID=Nowhere/Land:20260602T090000",
    "DTEND;TZID=Nowhere/Land:20260602T093000", "RRULE:FREQ=DAILY;COUNT=3", "EXDATE;TZID=Nowhere/Land:20260603T090000"))
eq(#list, 2, "an unknown zone still honours its exceptions")
eq(list[1].title, "Standup (09:00 Nowhere/Land)", "a time in an unknown zone is written, not converted")
eq(list[1].all_day, true)
eq(starts(list), "2026-06-01 22:00, 2026-06-03 22:00")
eq(list[1].finish - list[1].start, 86400)

-- All-day events.
list = events("2026-03-27 00:00", vevent("DTSTART;VALUE=DATE:20260328", "DTEND;VALUE=DATE:20260330"))
eq(starts(list), "2026-03-27 23:00")
eq(real_date("!%Y-%m-%d %H:%M", list[1].finish), "2026-03-29 22:00", "a day event ends at local midnight across a clock change")
eq(starts(events("2026-06-01 00:00", vevent("DTSTART;VALUE=DATE:20260602", "RRULE:FREQ=DAILY;COUNT=3", "EXDATE;VALUE=DATE:20260603"))),
    "2026-06-01 22:00, 2026-06-03 22:00")

-- Exceptions and changed occurrences.
local SERIES = PRAGUE .. vevent("UID:s", "SUMMARY:Class", "DTSTART;TZID=Europe/Prague:20260601T100000",
    "DTEND;TZID=Europe/Prague:20260601T110000", "RRULE:FREQ=WEEKLY;COUNT=4", "EXDATE:20260608T080000Z")
eq(starts(events("2026-06-01 00:00", SERIES)), "2026-06-01 08:00, 2026-06-15 08:00, 2026-06-22 08:00", "EXDATE in UTC")
local MOVED = vevent("UID:s", "SUMMARY:Class (moved)", "RECURRENCE-ID;TZID=Europe/Prague:20260615T100000",
    "DTSTART;TZID=Europe/Prague:20260616T140000", "DTEND;TZID=Europe/Prague:20260616T150000")
for _, body in { SERIES .. MOVED, MOVED .. SERIES } do
    list = events("2026-06-01 00:00", body)
    eq(starts(list), "2026-06-01 08:00, 2026-06-16 12:00, 2026-06-22 08:00", "a moved occurrence replaces the original")
    eq(list[2].title, "Class (moved)")
end
eq(starts(events("2026-05-01 00:00", SERIES .. vevent("UID:s", "RECURRENCE-ID:20260622T080000Z", "DTSTART:20260505T080000Z"), 10)),
    "2026-05-05 08:00", "an occurrence moved into the window appears although its series is outside")
eq(starts(events("2026-06-01 00:00", SERIES .. vevent("UID:s", "STATUS:CANCELLED", "RECURRENCE-ID;TZID=Europe/Prague:20260615T100000",
    "DTSTART;TZID=Europe/Prague:20260615T100000"))), "2026-06-01 08:00, 2026-06-22 08:00", "a cancelled occurrence is gone")
eq(starts(events("2026-06-01 00:00", SERIES .. MOVED:gsub("SUMMARY", "SEQUENCE:2\nSUMMARY") .. MOVED:gsub("0616T1", "0617T1"))),
    "2026-06-01 08:00, 2026-06-16 12:00, 2026-06-22 08:00", "the newest change of an occurrence counts")
eq(starts(events("2026-06-01 00:00", SERIES .. MOVED:gsub("RECURRENCE%-ID;", "RECURRENCE-ID;RANGE=THISANDFUTURE;"))),
    "2026-06-01 08:00, 2026-06-16 12:00", "a change to all later occurrences does not leave the old times")

-- Rules.
local function rule(now, start, text, days)
    return starts(events(now, vevent("DTSTART:" .. start .. "T120000Z", "RRULE:" .. text), days))
end
eq(rule("2026-01-01 00:00", "20260131", "FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=3", 120),
    "2026-01-31 12:00, 2026-02-28 12:00, 2026-03-31 12:00", "the last day of each month")
eq(rule("2028-02-01 00:00", "20260131", "FREQ=MONTHLY;BYMONTHDAY=-1", 30), "2028-02-29 12:00")
eq(rule("2026-01-01 00:00", "20260130", "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1;COUNT=3", 120),
    "2026-01-30 12:00, 2026-02-27 12:00, 2026-03-31 12:00", "the last weekday")
eq(rule("2026-01-01 00:00", "20260113", "FREQ=MONTHLY;BYDAY=2TU;COUNT=2", 90), "2026-01-13 12:00, 2026-02-10 12:00")
eq(rule("2026-01-01 00:00", "20260213", "FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13", 366), "2026-02-13 12:00, 2026-03-13 12:00, 2026-11-13 12:00")
eq(rule("2026-01-01 00:00", "20201126", "FREQ=YEARLY;BYMONTH=11;BYDAY=4TH", 366), "2026-11-26 12:00")
eq(rule("2026-01-01 00:00", "20260131", "FREQ=MONTHLY;COUNT=3", 366), "2026-01-31 12:00, 2026-03-31 12:00, 2026-05-31 12:00")
eq(rule("2026-01-01 00:00", "20240229", "FREQ=YEARLY", 366), "", "29 February waits for a leap year")
eq(rule("1997-08-01 00:00", "19970805", "FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=SU", 60),
    "1997-08-05 12:00, 1997-08-17 12:00, 1997-08-19 12:00, 1997-08-31 12:00", "the week starts on WKST")
eq(rule("2026-01-01 00:00", "20260105", "FREQ=DAILY;UNTIL=20260107T120000Z"), "2026-01-05 12:00, 2026-01-06 12:00, 2026-01-07 12:00")
eq(rule("2026-01-01 00:00", "20260105", "FREQ=YEARLY;BYWEEKNO=20", 366), "2026-01-05 12:00", "an unread rule part leaves the first occurrence")
eq(rule("2026-01-01 00:00", "20260105", "FREQ=DAILY;UNTIL=soon"), "2026-01-05 12:00", "an unreadable end does not repeat forever")
eq(starts(events("2026-01-01 00:00", vevent("DTSTART:20260105T120000Z", "RDATE:20260107T150000Z,20260105T120000Z"))),
    "2026-01-05 12:00, 2026-01-07 15:00")

-- Files that are too large, or built to be slow.
events("2026-06-01 00:00", "", 30, { SERIES, SERIES }, { 40000, 40000 })
eq(state.available, false)
assert(logs[#logs]:find("more than 64 KB", 1, true))
local respond = on_exec
on_exec = function(program, args)
    if args[4] == "read" then error("sandbox output budget exceeded") end
    return respond(program, args)
end
on_command_refresh({})
eq(state.available, false, "an unreadable directory shows no old events")
local wordy = {}
for index = 1, 150 do
    wordy[index] = vevent("UID:" .. index .. string.rep("u", 200), "DTSTART:20260602T090000Z",
        "SUMMARY:" .. string.rep('"', 200), "LOCATION:" .. string.rep("č", 100))
end
list = events("2026-06-01 00:00", table.concat(wordy), 30, nil, { 1000 })
assert(#list > 50 and #list < 100, "the list stays within the snapshot limit")

local seen = {}
for _, event in ipairs(events("2026-06-01 00:00", "", 30, { SERIES, SERIES })) do
    assert(not seen[event.id .. event.calendar], "ids are unique")
    seen[event.id .. event.calendar] = true
end
list = events("2026-06-01 00:00", SERIES .. SERIES)
eq(#list, 6)
assert(list[1].id ~= list[2].id, "the same event twice has two ids")

local hostile = {
    string.rep("a", 262000),
    "DTSTART" .. string.rep(";", 262000),
    string.rep('X;A="":', 37000),
    string.rep("\30", 262000),
    vevent("DTSTART:20200101T000000Z", "RRULE:" .. string.rep("A", 262000)),
    vevent("DTSTART:20200101T000000Z", "SUMMARY:" .. string.rep("č ", 80000)),
    string.rep(vevent("DTSTART:19000101T000000Z", "RRULE:FREQ=DAILY;COUNT=99999"), 3000),
    string.rep(vevent("DTSTART:19000101T000000Z", "RRULE:FREQ=MONTHLY;BYMONTHDAY=30;BYMONTH=2"), 2500),
    string.rep(vevent("DTSTART:19000101T000000Z", "RRULE:FREQ=YEARLY;BYDAY=MO,TU,WE,TH,FR,SA,SU"), 2500),
    PRAGUE .. string.rep(vevent("DTSTART;TZID=Europe/Prague:20260601T100000", "RRULE:FREQ=DAILY"), 2500),
    vevent("DTSTART:20200101T000000Z", "RRULE:FREQ=DAILY", "EXDATE:" .. string.rep("20260601T000000Z,", 15000)),
}
for index, text in ipairs(hostile) do
    sleeps, longest = 0, 0
    local began = os.clock()
    list = events("2026-06-01 00:00", "", 366, { text }, { 1000 })
    longest = math.max(longest, os.clock() - slept_at)
    assert(#list <= 200, "the published list is bounded")
    if report then print(index, #text, #list, "yields", sleeps, "longest", longest, "total", os.clock() - began) end
end

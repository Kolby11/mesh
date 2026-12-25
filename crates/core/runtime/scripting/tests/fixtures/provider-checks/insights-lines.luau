-- Provider check: runs after the shared host mocks and the provider in one
-- chunk. Stream lines carry JSON, so the check decodes the few shapes it sends.
local decoded = {}
mesh.json.decode = function(text)
    if decoded[text] == nil then error("not JSON: " .. text) end
    return decoded[text]
end
local function line(key, text, value)
    decoded[text] = value
    on_stream_batch({}, "python3", { key .. "\t" .. text }, 1)
end
local function days(count, value)
    local list = {}
    for index = 1, count do list[index] = value end
    return list
end

-- Off until enabled; enabled, the collector runs without a quote argument.
start({}); eq(#execs, 0, "disabled")
config_value = { enabled = true }
on_poll({})
eq(execs[1], "stream python3 -I -u modules/backend/modern-insights/src/collect.py offline")
eq(state.available, false); eq(state.cards, nil, "the untyped cards field is gone")

line("history", "h1", { day = "2026-12-25", seconds = days(49, 60), commits = {} })
eq(state.available, true); eq(state.history_day, "2026-12-25"); eq(#state.daily_seconds, 49); eq(#state.commits, 0)
line("history", "h2", { day = "2026-12-26", seconds = days(49, 0), commits = days(49, 2) })
eq(state.history_day, "2026-12-26"); eq(state.daily_seconds[49], 0); eq(state.commits[1], 2)
line("responses", "7", 7); eq(state.responses, 7)
on_stream_batch({}, "python3", { "responses\tnull" }, 1); eq(state.responses, nil)
on_stream_batch({}, "python3", { 'usage\t[{"total":1}]', "lyrics\t{}" }, 1)
eq(state.usage, '[{"total":1}]'); eq(state.lyrics, "{}")

-- Lines that are not what the collector writes change nothing.
for index, value in {
    { day = "tomorrow", seconds = days(49, 1), commits = {} },
    { day = "2026-12-27", seconds = days(50, 1), commits = {} },
    { day = "2026-12-27", seconds = days(49, 1.5), commits = {} },
    { day = "2026-12-27", seconds = days(49, -1), commits = {} },
    { day = "2026-12-27", seconds = days(49, "1"), commits = {} },
    { day = "2026-12-27", seconds = { 1, 2, extra = 3 }, commits = {} },
    { day = "2026-12-27", seconds = days(49, 1), commits = days(7, 1) },
    { day = "2026-12-27", seconds = days(49, 1) },
    { seconds = days(49, 1), commits = {} },
    "2026-12-27",
} do
    line("history", "bad" .. index, value)
    eq(state.history_day, "2026-12-26", "history " .. index); eq(state.daily_seconds[49], 0)
end
on_stream_batch({}, "python3", { "history\t{broken", "cards\t{}", "responses\t-1", "responses\tmany" }, 1)
decoded["-1"] = -1
on_stream_batch({}, "python3", { "responses\t-1" }, 1)
line("responses", "1.5", 1.5)
eq(state.history_day, "2026-12-26"); eq(state.responses, nil); eq(state.cards, nil)

-- Lines from a stream that is no longer current are dropped.
line("responses", "9", 9); eq(state.responses, 9)
decoded["4"] = 4
on_stream_batch({}, "python3", { "responses\t4" }, 2); eq(state.responses, 9)
check_utf8(state)

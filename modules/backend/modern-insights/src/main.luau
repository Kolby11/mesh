local DAYS = 49

local function empty()
    return { available = false, usage = "", lyrics = "", history_day = "", daily_seconds = {}, commits = {} }
end

state = empty()
local stream
-- What the running collector was started for: `spotify` or `offline`.
local mode

-- Whole non-negative counts, at most `DAYS` of them; anything else is nil.
local function counts(value)
    if type(value) ~= "table" or #value > DAYS then
        return nil
    end
    local seen = 0
    for _ in value do
        seen += 1
    end
    if seen ~= #value then
        return nil
    end
    for _, count in value do
        if type(count) ~= "number" or count < 0 or count % 1 ~= 0 then
            return nil
        end
    end
    return value
end

local function decode(data)
    local ok, value = pcall(mesh.json.decode, data)
    if ok then
        return value
    end
    return nil
end

-- A line the collector did not write this way is ignored whole.
local function apply(key, data)
    if key == "usage" or key == "lyrics" then
        state[key] = data
    elseif key == "history" then
        local value = decode(data)
        local day = type(value) == "table" and value.day
        local seconds = type(value) == "table" and counts(value.seconds)
        local commits = type(value) == "table" and counts(value.commits)
        if type(day) ~= "string" or not string.match(day, "^%d%d%d%d%-%d%d%-%d%d$") or not seconds or not commits
            or (#commits ~= 0 and #commits ~= #seconds) then
            return false
        end
        state.history_day, state.daily_seconds, state.commits = day, seconds, commits
    elseif key == "responses" then
        local value = if data == "null" then nil else decode(data)
        if data ~= "null" and (type(value) ~= "number" or value < 0 or value % 1 ~= 0) then
            return false
        end
        state.responses = value
    else
        return false
    end
    return true
end

-- Match the collector to the settings. A settings change runs `on_poll` even
-- while polling is off.
local function sync()
    local config = mesh.config() or {}
    local wanted = config.enabled and (config.spotify_lyrics and "spotify" or "offline") or nil
    if stream and wanted == mode then return end
    if stream then
        mesh.close_stream(stream)
        stream = nil
        state = empty()
    end
    mode = wanted
    if not wanted then
        mesh.service.set_poll_interval(0)
        return
    end
    stream = mesh.exec_stream("python3", { "-I", "-u", "modules/backend/modern-insights/src/collect.py", wanted }) or nil
    mesh.service.set_poll_interval(stream and 0 or 30000)
end

function start(self)
    sync()
end

function on_poll(self)
    sync()
end

function on_stream_batch(self, program, lines, id)
    if not stream or id ~= stream.id then return end
    for _, line in lines do
        local key, data = line:match("^(%a+)\t(.+)$")
        if key and apply(key, data) then
            state.available = true
        end
    end
end

function on_stream_closed(self, program, success, id)
    if not stream or id ~= stream.id then return end
    stream = nil
    mesh.service.set_poll_interval(30000)
end

function on_demand(self, active)
    if active then
        sync()
    elseif stream then
        mesh.close_stream(stream)
        stream = nil
    end
end

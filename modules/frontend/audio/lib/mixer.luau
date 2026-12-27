-- Presentation model for `mesh.audio-devices`: one entry per playing
-- application and the output devices. Like `model.luau` it holds no service
-- state; a view makes a reader reactive by assigning it to a global in an
-- effect.
local rules = require("@mesh/audio/level")
local mixer = {}

local found, devices = pcall(require, "mesh.audio-devices@>=1.0")
if not found then
    devices = nil
end

function mixer.available()
    return devices ~= nil and devices.available == true
end

function mixer.can_route()
    return mixer.available() and devices.can_route == true
end

local function list(value)
    return type(value) == "table" and value or {}
end

-- Applications with an audio stream, by name. An application that opens
-- several streams (a browser, one per tab) is one entry with the loudest
-- stream's level, muted only when all of its streams are.
--   key    stable identity, the application's name
--   ids    its stream ids
--   playback_ids  only streams that send audio to an output
--   output_id     common output, 0 when unknown, -1 when mixed
--   level  whole percent, 0..150
--   muted
--   icon   semantic icon name
function mixer.applications()
    local entries, by_name = {}, {}
    if not mixer.available() then
        return entries
    end
    for _, stream in list(devices.streams) do
        local name = tostring(stream.name or "")
        local entry = by_name[name]
        if entry == nil then
            entry = { key = name, name = name, ids = {}, playback_ids = {}, output_id = 0, level = 0, muted = true }
            by_name[name] = entry
            table.insert(entries, entry)
        end
        table.insert(entry.ids, stream.id)
        if stream.playback == true then
            local output = stream.output_id or 0
            if #entry.playback_ids == 0 then
                entry.output_id = output
            elseif entry.output_id ~= output then
                entry.output_id = -1
            end
            table.insert(entry.playback_ids, stream.id)
        end
        entry.level = math.max(entry.level, rules.whole(stream.volume, 150))
        entry.muted = entry.muted and stream.muted == true
    end
    for _, entry in entries do
        entry.icon = rules.icon(entry.level, entry.muted)
    end
    table.sort(entries, function(a, b)
        local left, right = string.lower(a.name), string.lower(b.name)
        if left == right then
            return a.name < b.name
        end
        return left < right
    end)
    return entries
end

-- Output devices in the provider's order: { id, name, active }.
function mixer.outputs()
    local entries = {}
    if not mixer.available() then
        return entries
    end
    for _, sink in list(devices.sinks) do
        table.insert(entries, { id = sink.id, name = tostring(sink.name or ""), active = sink.default == true })
    end
    return entries
end

local function find(key)
    for _, entry in mixer.applications() do
        if entry.key == key then
            return entry
        end
    end
    return nil
end

-- Actions apply to every stream of the application and return whether they
-- reached one.

function mixer.set_level(key, percent)
    local entry = find(key)
    if entry == nil then
        return false
    end
    local level = rules.whole(percent, 150)
    for _, id in entry.ids do
        devices.set_volume(id, level)
    end
    return true
end

function mixer.toggle_mute(key)
    local entry = find(key)
    if entry == nil then
        return false
    end
    for _, id in entry.ids do
        devices.set_muted(id, not entry.muted)
    end
    return true
end

local function known_output(id)
    if not mixer.available() then return false end
    for _, output in list(devices.sinks) do
        if output.id == id then return true end
    end
    return false
end

-- Returns a ticket so the caller can report a partial or failed group move.
-- Zero restores the system default without changing the default itself.
function mixer.route(key, id)
    if not mixer.can_route() then return nil end
    local entry = find(key)
    if not entry or #entry.playback_ids == 0 then return nil end
    if id ~= 0 and not known_output(id) then return nil end
    return devices.set_output(entry.playback_ids, id)
end

function mixer.select_output(id)
    if not known_output(id) then
        return false
    end
    devices.set_default(id)
    return true
end

return mixer

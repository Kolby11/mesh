-- Audio devices and per-application streams through wpctl.

state = { available = false, can_route = false, sinks = {}, sources = {}, streams = {} }

local POLL_MS = 3000
-- PipeWire Node/Metadata invalidations mark the lists dirty; the re-read runs
-- after a short delay so a volume drag costs one refresh, not one per step.
local IDLE_POLL_MS = 60000
local DIRTY_POLL_MS = 250
local monitor = nil
local dirty = false
local skip_first_poll = false
-- Without PipeWire every retry subscribes and spawns a failing wpctl, so the
-- retry delay doubles up to IDLE_POLL_MS until a read succeeds.
local retry_ms = POLL_MS

local function backoff()
    mesh.service.set_poll_interval(retry_ms)
    retry_ms = math.min(retry_ms * 2, IDLE_POLL_MS)
end

local function log_warn(message)
    mesh.log.warn("[wpctl-audio-devices] " .. message)
end

local function parse_node(line)
    local star, id, rest = line:match("^[%s│├└─]*(%*?)%s*(%d+)%.%s+(.+)$")
    if not id then return nil end
    local name, volume, muted = rest:match("^(.-)%s+%[vol:%s*([%d%.]+)(.*%].*)$")
    if not name then return nil end
    return {
        id = tonumber(id), name = name, default = star == "*",
        volume = math.floor((tonumber(volume) or 0) * 100 + 0.5), muted = muted:find("MUTED", 1, true) ~= nil,
    }
end

local function stream_volume(id)
    local result = mesh.exec("wpctl", { "get-volume", tostring(id) })
    if not result.success then return 0, false end
    local volume = tonumber((result.stdout or ""):match("Volume:%s*([%d%.]+)")) or 0
    return math.floor(volume * 100 + 0.5), (result.stdout or ""):find("MUTED", 1, true) ~= nil
end

local function route_args(id, serial)
    return { "-n", "default", "--", tostring(id), "target.object", serial, "Spa:Id" }
end

local function can_route()
    return mesh.service.can_exec("wpctl", { "inspect", "1" })
        and mesh.service.can_exec("pw-metadata", route_args(1, "-1"))
end

local function node_fields(id)
    local result = mesh.exec("wpctl", { "inspect", tostring(id) })
    if not result.success then return nil end
    local fields = {}
    for line in result.stdout:gmatch("[^\n]+") do
        local key, value = line:match('^%s*%*?%s*([%w%.%-]+)%s*=%s*"(.*)"$')
        if key then fields[key] = value end
    end
    return fields
end

local function camera_activity(sources, active)
    if not mesh.service.can_exec("wpctl", { "inspect", "1" }) then return nil end
    local checked, unknown = 0, false
    for name in pairs(active) do
        local id = sources[name]
        if not id then
            unknown = true
        else
            if checked >= 4 then return nil end
            checked += 1
            local fields = node_fields(id)
            -- A screen share can also be a Video/Source. Verify the device
            -- API and recheck the label in case the graph recycled the ID.
            if fields and fields["media.class"] == "Video/Source"
                and (fields["node.description"] == name or fields["node.nick"] == name or fields["node.name"] == name)
                and (fields["device.api"] == "v4l2" or fields["device.api"] == "libcamera"
                    or fields["api.v4l2.path"] or fields["api.libcamera.path"]) then
                return true
            end
            unknown = true
        end
    end
    if not unknown then return false end
    return nil
end

local function node_label(node)
    if type(node.description) == "string" and node.description ~= "" then return node.description end
    if type(node.nick) == "string" and node.nick ~= "" then return node.nick end
    return tostring(node.name or "")
end

local function stream_label(node)
    if type(node.app_name) == "string" and node.app_name ~= "" then return node.app_name end
    local label = node_label(node)
    return label ~= "" and label or tostring(node.media_name or "")
end

local function map_node(node, is_stream)
    return {
        id = tonumber(node.id),
        name = is_stream and stream_label(node) or node_label(node),
        default = not is_stream and node.default == true or false,
        volume = math.floor((tonumber(node.volume) or 0) * 100 + 0.5),
        muted = node.mute == true,
        playback = is_stream and true or nil,
    }
end

local function refresh()
    if type(mesh.pipewire_snapshot) == "function"
        and (mesh.service.has_capability("pipewire.observe") or mesh.service.has_capability("pipewire.control")) then
        local ok, snap = pcall(mesh.pipewire_snapshot)
        if ok and type(snap) == "table" and snap.success then
            local sinks, sources, streams = {}, {}, {}
            for _, node in ipairs(snap.sinks or {}) do
                sinks[#sinks + 1] = map_node(node, false)
            end
            for _, node in ipairs(snap.sources or {}) do
                sources[#sources + 1] = map_node(node, false)
            end
            for _, node in ipairs(snap.streams or {}) do
                if node.media_class == "Stream/Output/Audio" then
                    streams[#streams + 1] = map_node(node, true)
                end
            end
            state = {
                available = true, can_route = can_route(), sinks = sinks, sources = sources, streams = streams,
                privacy_indicators = mesh.config().privacy_indicators ~= false,
            }
            return
        end
    end
    local result = mesh.exec("wpctl", { "status" })
    if not result.success then
        state = { available = false, can_route = false, sinks = {}, sources = {}, streams = {} }
        return
    end
    local sinks, sources, streams = {}, {}, {}
    local sink_ids, targets = {}, {}
    local section, in_audio, in_video = nil, false, false
    local microphone, camera, seen_video_streams
    local inputs, video_sources, active_video = {}, {}, {}
    -- A stream's ports are listed beneath it, indented further.
    local stream_indent = nil
    local listener, capture = false, false
    local function finish_stream()
        -- A call can have capture and playback streams with the same app
        -- name. Grouping both would let speaker controls mute the microphone.
        local stream = streams[#streams]
        if stream and (listener or (capture and not stream.playback)) then
            table.remove(streams)
        end
        listener, capture = false, false
    end
    for line in (result.stdout or ""):gmatch("[^\n]+") do
        if line:match("^Audio") then
            in_audio = true
        elseif line:match("^Video") then
            in_audio, in_video, section = false, true, nil
        elseif line:match("^Settings") then
            break
        elseif in_video then
            if line:find("Sources:", 1, true) then section = "sources"
            elseif line:find("Streams:", 1, true) then section, seen_video_streams = "streams", true
            elseif line:find("Filters:", 1, true) then section = nil
            elseif section == "sources" then
                local id, name = line:match("^[%s│├└─]*%*?%s*(%d+)%.%s+(.-)%s*$")
                if id then video_sources[name] = video_sources[name] == nil and tonumber(id) or false end
            elseif section == "streams" then
                local name = line:match("^%s+%d+%.%s+[^<>]+<%s*(.-):[^:]+%s+%[active%]%s*$")
                if name then active_video[name] = true end
            end
        elseif in_audio then
            if line:find("Sinks:", 1, true) then section = "sinks"
            elseif line:find("Sources:", 1, true) then section = "sources"
            elseif line:find("Streams:", 1, true) then section, microphone = "streams", false
            elseif line:find("Devices:", 1, true) or line:find("Filters:", 1, true) then section = nil
            elseif section == "sinks" or section == "sources" then
                local node = parse_node(line)
                if node then
                    if section == "sinks" then
                        sinks[#sinks + 1] = node
                        sink_ids[node.name] = sink_ids[node.name] == nil and node.id or false
                    else
                        sources[#sources + 1] = node
                        inputs[node.name] = true
                    end
                end
            elseif section == "streams" and line:find("<.*:monitor_") then
                -- A visualizer listening to an output, not an application
                -- with sound of its own.
                listener = true
            elseif section == "streams" and line:find("<", 1, true) then
                local name, status = line:match("^%s+%d+%.%s+input_%S+%s+<%s*(.-):capture_%S+%s+%[(%w+)%]%s*$")
                if name then
                    capture = true
                    if status == "active" and inputs[name] then microphone = true end
                end
            elseif section == "streams" and #streams > 0 and line:match("^%s+%d+%.%s+output_") and line:find("%d") > stream_indent then
                local stream = streams[#streams]
                stream.playback = true
                local label = line:match(">%s*(.-):[^:]+%s+%[")
                if label then
                    local id = sink_ids[label] or false
                    if targets[stream.id] ~= nil and targets[stream.id] ~= id then id = false end
                    targets[stream.id] = id
                end
            elseif section == "streams" and not line:find("[<>]") then
                local indent = line:find("%d")
                stream_indent = stream_indent or indent
                local id, name = line:match("^%s+(%d+)%.%s+(.-)%s*$")
                if id and name ~= "" and indent == stream_indent then
                    finish_stream()
                    streams[#streams + 1] = { id = tonumber(id), name = name, default = false }
                end
            end
        end
    end
    finish_stream()
    for _, stream in streams do
        stream.volume, stream.muted = stream_volume(stream.id)
        stream.output_id = targets[stream.id] or nil
    end
    if seen_video_streams then camera = camera_activity(video_sources, active_video) end
    state = {
        available = true, can_route = can_route(), sinks = sinks, sources = sources, streams = streams,
        microphone_active = microphone, camera_active = camera, privacy_indicators = mesh.config().privacy_indicators ~= false,
    }
end

local function subscribe()
    monitor = mesh.pipewire_subscribe({ state_changes = true }) or nil
    mesh.service.set_poll_interval(monitor and IDLE_POLL_MS or POLL_MS)
end

function start(self)
    if not mesh.service.has_consumers() then return end
    subscribe()
    refresh()
    skip_first_poll = monitor ~= nil
end

function on_demand(self, active)
    if active then
        if not monitor then subscribe() end
        return
    end
    if monitor then mesh.close_stream(monitor) end
    monitor = nil
    dirty = false
    skip_first_poll = false
end

function on_poll(self)
    if skip_first_poll then
        skip_first_poll = false
        if monitor ~= nil and not dirty then return end
    end
    -- A native monitor that closed (PipeWire restarted, a connection error)
    -- is retried here; polling every POLL_MS without it spawns wpctl forever.
    if monitor == nil then subscribe() end
    -- Cleared before the read suspends, so a change that arrives during it
    -- schedules another one.
    if dirty then
        dirty = false
        mesh.service.set_poll_interval(IDLE_POLL_MS)
    end
    refresh()
    if state.available then
        retry_ms = POLL_MS
    elseif monitor == nil then
        backoff()
    end
end

function on_stream_batch(self, program, _lines, id)
    if monitor == nil or id ~= monitor.id or dirty then return end
    dirty = true
    mesh.service.set_poll_interval(DIRTY_POLL_MS)
end

function on_stream_closed(self, program, _success, id)
    if monitor ~= nil and id == monitor.id then
        monitor = nil
        dirty = false
        if state.available then
            mesh.service.set_poll_interval(POLL_MS)
        else
            backoff()
        end
    end
end

local function run(args)
    local result = mesh.exec("wpctl", args)
    if not result.success then log_warn("wpctl " .. tostring(args[1]) .. " failed: " .. (result.stderr or "unknown error")) end
    refresh()
    return { ok = result.success, error = result.stderr }
end

local function valid_id(id)
    return math.floor(tonumber(id) or -1) >= 0
end

local function by_id(nodes, id)
    for _, node in ipairs(nodes) do
        if node.id == id then return node end
    end
    return nil
end

-- PipeWire reuses graph IDs. Check the type and displayed identity at
-- dispatch time and address the destination by its non-recycled serial.
local function inspect(node, class)
    if not node then return nil end
    local fields = node_fields(node.id)
    if not fields or fields["media.class"] ~= class then return nil end
    local pinned = fields["node.dont-move"]
    if class == "Stream/Output/Audio" and (pinned == "true" or pinned == "1" or pinned == "yes") then return nil end
    for _, key in ipairs({ "application.name", "node.description", "node.nick", "node.name", "media.name" }) do
        if fields[key] == node.name then
            return (fields["object.serial"] or ""):match("^%d+$")
        end
    end
    return nil
end

function on_command_set_output(self)
    if not state.can_route then return { ok = false, error = "not_permitted" } end
    local payload = mesh.service.payload()
    local ids = payload.stream_ids
    if type(ids) ~= "table" or #ids == 0 or #ids > #state.streams then return { ok = false, error = "invalid_stream" } end
    local expected = payload.sink_id
    local target = "-1"
    if expected == 0 then
        for _, sink in ipairs(state.sinks) do
            if sink.default then expected = sink.id; break end
        end
        if expected == 0 then return { ok = false, error = "invalid_sink" } end
    else
        target = inspect(by_id(state.sinks, expected), "Audio/Sink")
        if not target then return { ok = false, error = "invalid_sink" } end
    end
    local seen, name = {}, nil
    for _, id in ipairs(ids) do
        local stream = by_id(state.streams, id)
        if not stream or not stream.playback or seen[id] or (name and stream.name ~= name) then
            return { ok = false, error = "invalid_stream" }
        end
        seen[id], name = true, stream.name
    end
    local moved = 0
    for _, id in ipairs(ids) do
        if not inspect(by_id(state.streams, id), "Stream/Output/Audio") then break end
        local result = mesh.exec("pw-metadata", route_args(id, target))
        if not result.success then break end
        moved += 1
    end
    refresh()
    if moved < #ids then return { ok = false, error = moved > 0 and "partial" or "route_failed" } end
    for _, id in ipairs(ids) do
        local stream = by_id(state.streams, id)
        if not stream or stream.name ~= name or stream.output_id ~= expected then
            return { ok = false, error = "unconfirmed" }
        end
    end
    return { ok = true }
end

function on_command_set_default(self)
    local id = mesh.service.payload().id
    if not valid_id(id) then return { ok = false, error = "invalid node" } end
    local node_id = math.floor(id)
    if type(mesh.pipewire_set_default) == "function" and mesh.service.has_capability("pipewire.control") then
        local res = mesh.pipewire_set_default(node_id)
        if not res.success then log_warn("pipewire_set_default failed: " .. (res.error or "unknown error")) end
        refresh()
        return { ok = res.success, error = res.error }
    end
    return run({ "set-default", tostring(node_id) })
end

function on_command_set_volume(self)
    local payload = mesh.service.payload()
    if not valid_id(payload.id) then return { ok = false, error = "invalid node" } end
    local node_id = math.floor(payload.id)
    local percent = math.max(0, math.min(150, math.floor(tonumber(payload.percent) or 0)))
    if type(mesh.pipewire_set_volume) == "function" and mesh.service.has_capability("pipewire.control") then
        local res = mesh.pipewire_set_volume(node_id, percent / 100)
        if not res.success then log_warn("pipewire_set_volume failed: " .. (res.error or "unknown error")) end
        refresh()
        return { ok = res.success, error = res.error }
    end
    return run({ "set-volume", tostring(node_id), tostring(percent) .. "%" })
end

function on_command_set_muted(self)
    local payload = mesh.service.payload()
    if not valid_id(payload.id) then return { ok = false, error = "invalid node" } end
    local node_id = math.floor(payload.id)
    local muted = payload.muted == true
    if type(mesh.pipewire_set_mute) == "function" and mesh.service.has_capability("pipewire.control") then
        local res = mesh.pipewire_set_mute(node_id, muted)
        if not res.success then log_warn("pipewire_set_mute failed: " .. (res.error or "unknown error")) end
        refresh()
        return { ok = res.success, error = res.error }
    end
    return run({ "set-mute", tostring(node_id), muted and "1" or "0" })
end

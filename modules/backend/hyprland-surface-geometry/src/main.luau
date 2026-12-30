state = { available = false, surfaces = {}, compositor_refraction = false }

local LEVELS = { [0] = "background", [1] = "bottom", [2] = "top", [3] = "overlay" }

local directory, stream
local pending = false
-- The host polls right after `start`, which has just read everything.
local just_started = false
local watched = {
    openlayer = true, closelayer = true, configreloaded = true,
    monitoradded = true, monitoraddedv2 = true, monitorremoved = true, monitorremovedv2 = true,
}

local function shell_value(command)
    local result = mesh.exec("sh", { "-c", command })
    if result.success and result.stdout ~= "" then return result.stdout end
end

local function socket_directory()
    local instance = shell_value("printf '%s' \"$HYPRLAND_INSTANCE_SIGNATURE\"")
    if not instance then return end
    local runtime = shell_value("printf '%s' \"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}\"")
    return runtime and runtime .. "/hypr/" .. instance
end

local function connect()
    local path = directory .. "/.socket2.sock"
    local subscription = mesh.socket_stream(path)
    if subscription then
        stream = type(subscription) == "table" and subscription.program or ("socket:" .. path)
    end
end

local function query(name)
    if not directory then return end
    local reply = mesh.socket_request(directory .. "/.socket.sock", "j/" .. name)
    if reply.success then
        local ok, value = pcall(mesh.json.decode, reply.response)
        if ok and type(value) == "table" then return value end
    end
end

local function integer(x)
    return type(x) == "number" and x % 1 == 0 and x >= -2147483648 and x <= 2147483647
end

-- hyprglass refracts the real desktop behind whitelisted layers, windows
-- included, so MESH leaves refraction over its wallpaper to it while loaded.
local function draws_glass()
    local plugins = query("plugin list")
    if not plugins then return false end
    for _, plugin in ipairs(plugins) do
        if type(plugin) == "table" and type(plugin.name) == "string" and plugin.name:lower() == "hyprglass" then
            return true
        end
    end
    return false
end

local function refresh()
    local source = stream
    local monitors = query("monitors")
    local layers = monitors and query("layers")
    local glass = layers ~= nil and draws_glass()
    if source ~= stream then return end
    local surfaces = {}
    if layers then
        for _, monitor in ipairs(monitors) do
            if type(monitor) ~= "table" or type(monitor.name) ~= "string"
                or not integer(monitor.x) or not integer(monitor.y) then continue end
            local output = layers[monitor.name]
            if type(output) ~= "table" or type(output.levels) ~= "table" then continue end
            for index, level in output.levels do
                if type(level) ~= "table" then continue end
                local layer_name = LEVELS[tonumber(index)]
                for stack, layer in ipairs(level) do
                    if type(layer) ~= "table" or type(layer.namespace) ~= "string" or layer.namespace == ""
                        or not integer(layer.pid) or layer.pid <= 0 or not integer(layer.x) or not integer(layer.y)
                        or not integer(layer.w) or layer.w <= 0 or not integer(layer.h) or layer.h <= 0 then continue end
                    local x, y = layer.x - monitor.x, layer.y - monitor.y
                    if not integer(x) or not integer(y) then continue end
                    table.insert(surfaces, {
                        namespace = layer.namespace, pid = layer.pid, output = monitor.name,
                        x = x, y = y, width = layer.w, height = layer.h, layer = layer_name, stack = stack,
                    })
                end
            end
        end
        table.sort(surfaces, function(a, b)
            if a.output ~= b.output then return a.output < b.output end
            if a.namespace ~= b.namespace then return a.namespace < b.namespace end
            if a.pid ~= b.pid then return a.pid < b.pid end
            if a.x ~= b.x then return a.x < b.x end
            if a.y ~= b.y then return a.y < b.y end
            if a.width ~= b.width then return a.width < b.width end
            return a.height < b.height
        end)
    end
    state = { available = layers ~= nil, surfaces = surfaces, compositor_refraction = glass }
end

function on_poll(self)
    if not directory then return end
    local fresh = just_started and stream ~= nil and not pending
    just_started = false
    if fresh then return end
    pending = false
    if not stream then connect() end
    refresh()
    if not pending then mesh.service.set_poll_interval(stream and 60000 or 5000) end
end

function start(self)
    directory = socket_directory()
    if not directory then
        mesh.service.set_poll_interval(0)
        return
    end
    on_poll(self)
    just_started = state.available
end

local function request_refresh()
    if not pending then
        pending = true
        mesh.service.set_poll_interval(100)
    end
end

function on_stream_batch(self, program, lines)
    if program ~= stream or pending then return end
    for _, line in ipairs(lines) do
        if watched[line:match("^(%w+)>>")] then
            request_refresh()
            return
        end
    end
end

function on_stream_closed(self, program)
    if program ~= stream then return end
    stream, pending = nil, false
    state = { available = false, surfaces = {}, compositor_refraction = false }
    mesh.service.set_poll_interval(5000)
end

function on_command_refresh(self)
    if not directory then return { ok = false, error = "Hyprland session unavailable" } end
    request_refresh()
    return { ok = true }
end

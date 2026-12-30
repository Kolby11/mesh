-- Platform power profile through power-profiles-daemon's D-Bus interface.
-- powerprofilesctl is a Python script: each call costs ~0.2 s of CPU, so the
-- provider reads and writes the daemon's properties on the bus instead.

state = { available = false, profile = "balanced", profiles = {} }

-- The daemon announces profile changes on the bus; polling is only the
-- fallback when that subscription is unavailable.
local IDLE_POLL_MS = 60000
local UNMONITORED_POLL_MS = 5000
local DESTINATION = "net.hadess.PowerProfiles"
local PATH = "/net/hadess/PowerProfiles"
local INTERFACE = "net.hadess.PowerProfiles"
local monitor = nil
-- The host polls right after `start`, which has just read everything.
local just_started = false
local KNOWN = { ["power-saver"] = true, balanced = true, performance = true }

local function log_warn(message)
    mesh.log.warn("[power-profiles-daemon] " .. message)
end

-- D-Bus variants arrive as `{ signature, value }` at every nesting level.
local function plain(entry)
    while type(entry) == "table" and entry.signature ~= nil and entry.value ~= nil do
        entry = entry.value
    end
    return entry
end

local function properties_call(member, signature, args)
    return mesh.dbus_call("system", {
        destination = DESTINATION,
        path = PATH,
        interface = "org.freedesktop.DBus.Properties",
        member = member,
        signature = signature,
        args = args,
    })
end

local function refresh()
    local reply = properties_call("GetAll", "s", { INTERFACE })
    if not reply.success then
        state = { available = false, profile = "balanced", profiles = {} }
        return
    end
    local properties = plain(reply.body[1]) or {}
    local profiles = {}
    for _, entry in ipairs(plain(properties.Profiles) or {}) do
        local name = plain(plain(entry).Profile)
        if KNOWN[name] then profiles[#profiles + 1] = name end
    end
    local profile = plain(properties.ActiveProfile)
    state = {
        available = true,
        profile = type(profile) == "string" and profile or "balanced",
        profiles = profiles,
    }
end

local function subscribe()
    monitor = mesh.dbus_subscribe("system", {
        sender = DESTINATION,
        path_namespace = PATH,
        interface = "org.freedesktop.DBus.Properties",
        member = "PropertiesChanged",
    }) or nil
    mesh.service.set_poll_interval(monitor and IDLE_POLL_MS or UNMONITORED_POLL_MS)
end

function start(self)
    if not mesh.service.has_consumers() then return end
    subscribe()
    refresh()
    just_started = state.available
end

function on_demand(self, active)
    if active then
        if not monitor then subscribe() end
        return
    end
    if monitor then mesh.close_stream(monitor) end
    monitor = nil
    just_started = false
end

function on_poll(self)
    local fresh = just_started and monitor ~= nil
    just_started = false
    if fresh then return end
    if not monitor then subscribe() end
    refresh()
end

function on_stream_batch(self, program, _lines, id)
    if monitor ~= nil and id == monitor.id then
        refresh()
    end
end

function on_stream_closed(self, program, _success, id)
    if monitor ~= nil and id == monitor.id then
        monitor = nil
        mesh.service.set_poll_interval(UNMONITORED_POLL_MS)
    end
end

function on_command_set_profile(self)
    local profile = tostring(mesh.service.payload().profile or "")
    if not KNOWN[profile] then
        return { ok = false, error = "unknown profile" }
    end
    local result = properties_call("Set", "ssv", {
        INTERFACE,
        "ActiveProfile",
        { signature = "s", value = profile },
    })
    if not result.success then
        log_warn("setting the profile failed: " .. (result.error or "unknown error"))
    end
    refresh()
    return { ok = result.success, error = result.error }
end

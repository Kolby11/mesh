state = { available = false, enabled = false, screen_reader_requested = false }

local BUS = "org.a11y.Bus"
local PATH = "/org/a11y/bus"
local STATUS = "org.a11y.Status"
local PROPERTIES = "org.freedesktop.DBus.Properties"
local monitor = nil

local function call(member, signature, args)
    return mesh.dbus_call("session", {
        destination = BUS, path = PATH, interface = PROPERTIES,
        member = member, signature = signature, args = args,
    })
end

local function refresh()
    local reply = call("GetAll", "s", { STATUS })
    local body = reply.success and reply.body and reply.body[1]
    local values = body and body.value or {}
    local enabled = values.IsEnabled and values.IsEnabled.value
    local requested = values.ScreenReaderEnabled and values.ScreenReaderEnabled.value
    state = {
        available = type(enabled) == "boolean",
        enabled = enabled == true,
        screen_reader_requested = requested == true,
    }
end

local function subscribe()
    monitor = mesh.dbus_subscribe("session", {
        sender = BUS, path_namespace = PATH, interface = PROPERTIES, member = "PropertiesChanged",
    }) or nil
    mesh.service.set_poll_interval(monitor and 60000 or 10000)
end

function start(self)
    if not mesh.service.has_consumers() then return end
    subscribe()
    refresh()
end

function on_demand(self, active)
    if active or not monitor then return end
    mesh.close_stream(monitor)
    monitor = nil
end

function on_poll(self)
    if not monitor then subscribe() end
    refresh()
end

function on_stream_batch(self, _program, _lines, id)
    if monitor and monitor.id == id then refresh() end
end

function on_stream_closed(self, _program, _success, id)
    if not monitor or monitor.id ~= id then return end
    monitor = nil
    mesh.service.set_poll_interval(10000)
end

function on_command_set_enabled(self)
    local enabled = mesh.service.payload().enabled
    if type(enabled) ~= "boolean" then return { ok = false, error = "invalid_value" } end
    refresh()
    if not state.available then return { ok = false, error = "unavailable" } end
    if state.enabled == enabled then return { ok = true } end
    -- Removing desktop access while a reader is requested can leave its user
    -- unable to reach the switch. Only the desktop owns that preference.
    if not enabled and state.screen_reader_requested then
        return { ok = false, error = "screen_reader_requested" }
    end
    local reply = call("Set", "ssv", { STATUS, "IsEnabled", { signature = "b", value = enabled } })
    refresh()
    if not reply.success or not state.available or state.enabled ~= enabled then
        return { ok = false, error = "accessibility_not_applied" }
    end
    return { ok = true }
end

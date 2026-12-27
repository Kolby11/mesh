local requested = {}
local accept = true
mesh.wayland_can_inhibit_idle = function() return true end
mesh.wayland_resume_idle_inhibition = function() return false end
mesh.wayland_inhibit_idle = function(enabled)
    table.insert(requested, enabled)
    return accept
end
mesh.service.can_exec = function(program)
    eq(program, "sh", "native cannot depend on systemd-inhibit")
    return false
end
local me = { storage = { inhibited = true, managed = true } }
local function caffeine(enabled)
    payload_value = { enabled = enabled }
    return on_command_set_inhibited(me).ok
end
start(me)
eq(state.available, false)
eq(state.managed, false, "timer grants are independent")
eq(interval, 0)
payload_value = { enabled = true }
eq(on_command_set_managed(me).ok, false)
eq(state.inhibit_available, true)
eq(state.inhibited, false, "session-only")
eq(caffeine(true), true)
eq(caffeine(true), true)
eq(#requested, 1)
eq(requested[1], true)
eq(state.inhibited, true)
eq(caffeine(false), true)
eq(requested[2], false)
eq(state.inhibited, false)
accept = false
eq(caffeine(true), false)
eq(state.inhibit_available, false)
eq(state.inhibited, false)
accept = true
eq(caffeine(true), true)
eq(state.inhibit_available, true)
eq(state.inhibited, true)
eq(#execs, 0, "native never starts a second inhibitor")

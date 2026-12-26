-- Caffeine and the idle daemon fail independently.
now = 0
os = setmetatable({ time = function() return now end }, { __index = os })
local me = { storage = { managed = true } }
local function caffeine(on) payload_value = { enabled = on }; return on_command_set_inhibited(me).ok end
start(me); on_poll(me)
on_stream_event(me, { type = "exited", code = 127, stream = { id = stream_seq } })
eq(state.available, false, "no hypridle"); eq(state.inhibit_available, true, "caffeine needs no hypridle")
eq(caffeine(true), true); eq(state.inhibited, true)
-- A lock that is lost later can be taken again.
now += 60; on_stream_event(me, { type = "exited", code = 1, stream = { id = stream_seq } })
eq(state.inhibited, false); eq(state.inhibit_available, true)
eq(caffeine(true), true); on_stream_event(me, { type = "exited", code = 1, stream = { id = stream_seq } })
eq(state.inhibit_available, false, "a refused lock")
eq(caffeine(true), true); eq(state.inhibit_available, true); eq(caffeine(false), true)
eq(caffeine(true), true)
local failed = stream_seq
now += 60
on_stream_event(me, { type = "failed", error = "lost stream", stream = { id = failed } })
eq(state.inhibited, false); eq(state.inhibit_available, true)
eq(caffeine(true), true)
on_stream_event(me, { type = "exited", code = 1, stream = { id = failed } })
eq(state.inhibited, true, "late exit cannot cancel a replacement")
eq(caffeine(false), true)
stream_fails = true
eq(caffeine(true), false); eq(state.inhibit_available, false, "no systemd-inhibit")
mesh.service.can_exec = function() return false end
stream_fails = false
start(me)
eq(state.inhibit_available, false, "no native protocol or fallback grant")
eq(caffeine(true), false, "no unapproved fallback command")

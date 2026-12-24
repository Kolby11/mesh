-- Hyprland closes the event stream of a subscriber that falls behind.
local opens, reachable, timers = 0, true, {}
task = { cancel = noop, delay = function(_, fn) timers[#timers + 1] = fn; return {} end }
mesh.wayland_subscribe = function() return nil end
mesh.read_file = function() return { success = false } end
mesh.socket_stream = function()
    if not reachable then return false end
    opens += 1; stream_seq += 1
    return { id = stream_seq, program = "socket" }
end
mesh.socket_request = function() return { success = true, response = {} } end
on_exec = function(_, args) return { success = true, stdout = (args[2] or ""):find("SIGNATURE", 1, true) and "sig" or "/run", stderr = "" } end
local me = { storage = {}, WorkspaceChanged = { fire = noop }, WindowChanged = { fire = noop } }
start(me); on_poll(me)
eq(opens, 1); local settled = interval
reachable = false
on_stream_closed(me, "socket", false, stream_seq)
assert(interval < settled, "polls faster without the stream")
on_poll(me); assert(interval < settled); eq(opens, 1)
reachable = true
execs = {}; on_poll(me)
eq(opens, 2, "the stream is opened again"); eq(interval, settled)
for _, call in execs do assert(not call:find("^sh"), "the session is not looked up again: " .. call) end
on_poll(me); eq(opens, 2)

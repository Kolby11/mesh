-- The host polls right after `start`. While an event source is open, that poll
-- must not repeat what `start` read, unless something changed in between.
task = { cancel = noop, delay = function() return {} end, spawn = noop, now = function() return 0 end }
mesh.read_file = function() return { success = false } end
mesh.socket_stream = function() stream_seq += 1; return { id = stream_seq, program = "socket" } end
mesh.dbus_call = function(_, call)
    execs[#execs + 1] = call.member
    return { success = true, body = { { ActiveProfile = "balanced", Profiles = {} } } }
end
local REPLIES = {
    ["j/monitors all"] = { { name = "DP-1", width = 1920, height = 1080 } },
    ["j/clients"] = { { class = "editor", address = "0x1" } },
}
mesh.socket_request = function(_, request)
    execs[#execs + 1] = request
    return { success = true, response = REPLIES[request] or (request:find("getoption") and { int = 0 }) or {} }
end
on_exec = function(program, args)
    local script = args[2] or ""
    local text = script:find("SIGNATURE", 1, true) and "sig" or script:find("XDG_RUNTIME", 1, true) and "/run"
        or program == "timedatectl" and "Timezone=UTC\n" or "/walls\0"
    return { success = true, stdout = text, stderr = "" }
end
local me = { storage = {} }

start(me)
assert(#execs > 0 and state.available, "start reads")
local once = #execs
on_poll(me); eq(#execs, once, "first poll")
on_poll(me); assert(#execs > once, "later polls read again")

-- A setting committed while `start` was reading still reaches the first poll.
if pinned_ids or directory_setting then
    config_value = {}; start(me)
    config_value = { pinned = { "viewer" }, directory = "/other" }
    execs = {}; on_poll(me); assert(#execs > 0, "changed settings are read")
end

-- So does an event the host delivers before that poll.
if WATCHED_EVENTS or watched then
    start(me)
    on_stream_batch(me, "socket", { "configreloaded>>" }, stream_seq)
    execs = {}; on_poll(me); assert(#execs > 0, "a reported change is read")
end

-- Readers that leave before the first poll take its skip with them.
if on_demand then
    start(me)
    consumers = false; on_demand(me, false)
    consumers = true; on_demand(me, true)
    execs = {}; on_poll(me); assert(#execs > 0, "a new reader gets a reading")
end

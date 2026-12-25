-- The host polls right after `start`; that poll must not repeat its reads.
mesh.read_file = function() return { success = false } end
mesh.pipewire_subscribe = function() stream_seq += 1; return { id = stream_seq, program = "pw" } end
local function work() return #execs end
start({}); local once = work(); assert(once > 0 and state.available)
on_poll({}); eq(work(), once, "first poll")
on_poll({}); assert(work() > once, "later polls read again")
-- Without a reader `start` reads nothing, and the first reader gets a reading.
if on_command_refresh then
    on_poll({}); consumers = false; execs = {}; start({}); eq(#execs, 0); consumers = true; on_poll({}); assert(#execs > 0)
end

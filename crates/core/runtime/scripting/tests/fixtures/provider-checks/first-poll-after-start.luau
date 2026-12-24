-- The host polls right after `start`; that poll must not repeat its reads.
local fetches = 0
mesh.http_request = function() fetches += 1; return { success = true, body = { current = { temperature_2m = 1, apparent_temperature = 1 } } } end
mesh.read_file = function() return { success = false } end
mesh.pipewire_subscribe = function() stream_seq += 1; return { id = stream_seq, program = "pw" } end
config_value = { latitude = 1, longitude = 2 }
local function work() return #execs + fetches end
start({}); local once = work(); assert(once > 0 and state.available)
on_poll({}); eq(work(), once, "first poll")
on_poll({}); assert(work() > once, "later polls read again")
-- A setting changed while `start` waited is not lost.
start({}); config_value = { latitude = 1, longitude = 2, unit = "F" }
if fetches > 0 then once = work(); on_poll({}); eq(work(), once + 1); eq(state.unit, "F") end
-- Without a reader `start` reads nothing, and the first reader gets a reading.
if on_command_refresh and fetches == 0 then
    on_poll({}); consumers = false; execs = {}; start({}); eq(#execs, 0); consumers = true; on_poll({}); assert(#execs > 0)
end

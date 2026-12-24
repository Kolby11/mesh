now = 0
os = setmetatable({ time = function() return now end }, { __index = os })
local server = false
on_exec = function(_, args)
    if not server then return { success = false, stdout = "", stderr = "refused" } end
    return { success = true, stdout = args[1] == "get-sink-volume" and "front: 1 / 40% / 0 dB" or "Mute: no" }
end
local me = { VolumeChanged = { fire = noop } }
local function run(seconds)
    local stop = now + seconds
    while now + interval / 1000 <= stop do
        now += interval / 1000
        on_poll(me)
        if not server then on_stream_closed(me, "pactl", false) end
    end
    now = stop
end
start(me); on_poll(me); on_stream_closed(me, "pactl", false)
run(300); assert(#execs < 80, "without a server the retry backs off: " .. #execs)
server = true; run(60)
assert(state.available and state.percent == 40); eq(interval, 30000, "the stream replaces polling")
now += 60; on_stream_closed(me, "pactl", false); eq(interval, 250, "a restarted server is retried at once")
execs = {}; on_poll(me); eq(execs[1], "stream pactl subscribe"); eq(interval, 30000)

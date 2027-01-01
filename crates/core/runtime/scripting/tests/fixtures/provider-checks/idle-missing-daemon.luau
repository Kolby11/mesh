-- 60 s with no hypridle: `sh` starts and exits 127.
local now, launches, missing = 0, 0, true
os = setmetatable({ time = function() return now end }, { __index = os })
mesh.paths = { runtime = "/tmp" }
mesh.write_file = function() return { success = true } end
mesh.service.has_capability = function() return true end
mesh.exec_stream = function() launches += 1; return { id = launches, program = "sh" } end
local function run(seconds)
    local stop, due = now + seconds, now + interval / 1000
    while due <= stop do
        now = due
        local before = launches
        on_poll({})
        if launches > before and missing then on_stream_event({}, { type = "exited", code = 127, stream = { id = launches } }) end
        due = now + interval / 1000
    end
    now = stop
end
start({ storage = { managed = true } })
run(60)
assert(launches == 1 and state.available == false and state.running == false)
missing = false; run(600)
assert(state.available and state.running, "an installed hypridle is noticed")
local count = launches
now += 100; on_stream_event({}, { type = "exited", code = 1, stream = { id = launches } })
eq(interval, 5000, "a steady daemon restarts promptly")
on_poll({}); eq(launches, count + 1)
on_stream_event({}, { type = "exited", code = 1, stream = { id = launches } }); eq(interval, 10000)

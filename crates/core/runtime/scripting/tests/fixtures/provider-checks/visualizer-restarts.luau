local now, launches = 0, 0
mesh.exec_stream = function() launches += 1; return { id = launches, program = "sh" } end
start({})
on_stream_closed({}, "sh", false, launches)
while now + interval / 1000 <= 600 do
    now += interval / 1000; on_poll({}); on_stream_closed({}, "sh", false, launches)
end
assert(launches <= 9 and state.available == false)
on_poll({}); on_stream_batch({}, "sh", { "500;600" }, launches); assert(state.available)
eq(interval, 0)
on_stream_closed({}, "sh", false, launches); eq(interval, 5000, "frames reset the back-off")

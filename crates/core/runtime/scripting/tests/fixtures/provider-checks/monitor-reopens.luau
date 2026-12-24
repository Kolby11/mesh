local opens = 0
mesh.dbus_subscribe = function() opens += 1; stream_seq += 1; return { id = stream_seq, program = "monitor" } end
on_dbus = function() return { success = false } end
start({}); on_poll({}); eq(opens, 1)
on_stream_closed({}, "monitor", false, stream_seq); on_poll({}); eq(opens, 2); on_poll({}); eq(opens, 2)

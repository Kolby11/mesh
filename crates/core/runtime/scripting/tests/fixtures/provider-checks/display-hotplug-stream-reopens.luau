-- Without consumers nothing polls, but automatic profiles still need events.
local opens, timers = 0, {}
task = { cancel = noop, delay = function(_, fn) timers[#timers + 1] = fn; return {} end }
mesh.socket_stream = function() opens += 1; stream_seq += 1; return { id = stream_seq, program = "socket" } end
mesh.socket_request = function() return { success = true, response = {} } end
on_exec = function() return { success = true, stdout = "sig" } end
consumers = false
start({ storage = { profiles = { { name = "desk", auto = true, outputs = {} } } } }); eq(opens, 1)
on_stream_closed({}, "socket", false, stream_seq); eq(#timers, 1)
timers[1](); eq(opens, 2)

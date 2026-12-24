local uptime, busy, idle = 100, 1000, 1000
mesh.read_file = function(path)
    local text = path == "/proc/uptime" and uptime .. " 0" or path == "/proc/stat" and string.format("cpu %d 0 0 %d 0 0 0 0\n", busy, idle)
    return { success = text and true or false, contents = text or nil }
end
start({}); uptime += 0.01; busy += 1; on_poll({})
eq(state.cpu, 0, "a 10 ms sample is noise"); eq(#state.cpu_history, 1)
uptime += 2; busy += 49; idle += 150; on_poll({}); eq(state.cpu, 25)
on_demand({}, false); on_poll({}); eq(#state.cpu_history, 1)

interval, payload_value, consumers, execs, config_value, logs = nil, {}, true, {}, {}, {}
events_out = {}
function noop() end
stream_seq = 0
mesh = {
    exec = function(program, args) execs[#execs+1] = program .. " " .. table.concat(args, " "); return on_exec and on_exec(program, args) or { success = true, stdout = "", stderr = "" } end,
    exec_stream = function(program, args) execs[#execs+1] = "stream " .. program .. " " .. table.concat(args, " "); if stream_fails then return false end; stream_seq += 1; return { id = stream_seq, program = program } end,
    close_stream = function() return true end,
    dbus_subscribe = function() stream_seq += 1; return { id = stream_seq, program = "monitor" } end,
    dbus_call = function(bus, call) return on_dbus(bus, call) end,
    log = { warn = function(m) logs[#logs+1] = m end, info = noop, debug = noop, error = noop },
    json = { decode = function(v) return v end, encode = function(v) return v end },
    paths = { home = "/home/test", config = "/home/test/.config", data = "/home/test/.local/share", cache = "/home/test/.cache", runtime = "/tmp" },
    read_file = function() return { success = false } end,
    write_file = function() return { success = true } end,
    config = function() return config_value end,
    diagnostics = { healthy = noop, degraded = noop, unavailable = noop },
    service = { set_poll_interval = function(ms) interval = ms end, payload = function() return payload_value end,
        has_consumers = function() return consumers end, can_exec = function() return true end, has_capability = function() return false end },
}
function check_utf8(value, path)
    path = path or "state"
    if type(value) == "string" then
        if not utf8.len(value) then error("snapshot fails: " .. path .. " is not UTF-8", 0) end
    elseif type(value) == "table" then
        for k, v in pairs(value) do check_utf8(v, path .. "." .. tostring(k)) end
    end
end
function eq(a, b, what) if a ~= b then error((what or "") .. ": expected " .. tostring(b) .. ", got " .. tostring(a), 2) end end

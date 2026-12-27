local delayed = {}
local now = 1765051200.625
task = { now = function() return now end, delay = function(ms, fn) local h = { ms = ms, fn = fn }; delayed[#delayed+1] = h; return h end, cancel = function(h) h.cancelled = true end }
local function run_delayed() local due = delayed; delayed = {}; for _, h in due do if not h.cancelled then h.fn() end end end
position, applied, status, seek_ok = 10, 10, "Paused", true
on_exec = function(program, args)
    for i, a in args do
        if a == "position" then if not seek_ok then return { success = false, stdout = "", stderr = "no" } end; applied = tonumber(args[i + 1]); return { success = true, stdout = "", stderr = "" } end
    end
    return { success = true, stdout = string.format("%s\tplayer.instance1\t200000000\t%d\t\tA\tB\tC", status, position * 1e6), stderr = "" }
end
local me = { TrackChanged = { fire = noop } }
start(me); eq(state.position, 10); eq(interval, 60000)
eq(state.updated_at, now, "fractional sample time")
-- The player still reports the old position while the command returns.
payload_value = { position = 90 }
eq(on_command_seek(me).ok, true); eq(state.position, 10)
eq(#delayed, 1, "resample scheduled"); eq(delayed[1].ms, 300)
now += 0.3
position = applied; run_delayed(); eq(state.position, 90, "paused seek published")
eq(state.updated_at, now, "seek published at the sample time")
-- A burst resamples once, after the last seek.
execs = {}
payload_value = { position = 20 }; on_command_seek(me); payload_value = { position = 30 }; on_command_seek(me)
position = applied; run_delayed()
eq(#execs, 3, "two seeks and one sample"); eq(state.position, 30)
-- A step smaller than the poll tolerance is still published.
payload_value = { position = 31 }; on_command_seek(me); position = applied; run_delayed(); eq(state.position, 31)
seek_ok = false; eq(on_command_seek(me).ok, false); eq(#delayed, 0)
payload_value = { position = -1 }; eq(on_command_seek(me).ok, false)
print("mpris seek check ok")

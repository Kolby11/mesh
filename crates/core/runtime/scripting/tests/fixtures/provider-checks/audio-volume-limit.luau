level = 92
mesh.pipewire_subscribe = function() return { program = "pw" } end
on_exec = function(program, args)
    if args[1] == "get-volume" then return { success = true, stdout = string.format("Volume: %.2f", level / 100) } end
    if args[1] == "get-sink-volume" then return { success = true, stdout = "front: 1 / " .. level .. "% / 0 dB" } end
    if args[1] == "get-sink-mute" then return { success = true, stdout = "Mute: no" } end
    if args[1] == "set-volume" or args[1] == "set-sink-volume" then
        local up, down, set = args[3]:match("^%+?5%%%+?$"), args[3]:find("-", 1, true), args[3]:match("^([%d%.]+)%%$")
        if up then level += 5 elseif down then level -= 5 elseif set then level = tonumber(set) end
    end
    return { success = true, stdout = "", stderr = "" }
end
local me = { VolumeChanged = { fire = noop } }
start(me); on_poll(me); eq(state.percent, 92)
-- Key repeat: three presses before the monitor reports back.
on_command_volume_up(me); on_command_volume_up(me); on_command_volume_up(me)
eq(level, 100, "device volume"); on_poll(me); eq(state.percent, 100)
on_command_volume_down(me); on_command_volume_down(me); eq(level, 90); on_command_volume_up(me); eq(level, 95, "no step lost")
payload_value = { percent = 20 }; on_command_set_volume(me); on_command_volume_up(me); eq(level, 25)
level = 130; on_poll(me); eq(state.percent, 100, "another client boosted the sink")
-- A read that started before a write must not undo it.
level = 50; on_poll(me)
local read = coroutine.create(function() on_poll(me) end)
local plain = mesh.exec
mesh.exec = function(p, a) local r = plain(p, a); if coroutine.running() == read then coroutine.yield() end; return r end
coroutine.resume(read)
on_command_volume_up(me)
while coroutine.status(read) ~= "dead" do coroutine.resume(read) end
on_command_volume_up(me); eq(level, 60, "a stale read lost a step")

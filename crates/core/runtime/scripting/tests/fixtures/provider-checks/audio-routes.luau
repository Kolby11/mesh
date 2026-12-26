mesh.pipewire_subscribe = function() return { id = 1 } end
local allowed, fail, unchanged, wrong_name, pinned = true, nil, false, false, false
local routes = { [71] = 40, [72] = 41 }
local names = { [40] = "Speakers", [41] = "Headset", [71] = "Browser", [72] = "Browser", [73] = "Microphone", [74] = "Music" }
local moves = 0
mesh.service.can_exec = function(program) return allowed or program ~= "pw-metadata" end
local function graph()
    return string.format([[
Audio
 ├─ Sinks:
 │  *   40. Speakers                              [vol: 0.40]
 │      41. Headset                               [vol: 0.60]
 ├─ Sources:
 │  *   42. Mic                                   [vol: 1.00]
 └─ Streams:
        71. Browser
             112. output_FL       > %s:playback_FL  [active]
             113. output_FR       > %s:playback_FR  [active]
        72. Browser
             114. output_MONO     > %s:playback_MONO  [paused]
        73. Microphone
             115. input_FL        < Mic:capture_FL  [active]
        74. Music
             116. output_FL       > Speakers:playback_FL  [active]
        75. Analyzer
             117. input_MONO      < Speakers:monitor_MONO  [active]
Video
]], names[routes[71]], names[routes[71]], names[routes[72]])
end
function on_exec(program, args)
    if program == "pw-metadata" then
        local id = tonumber(args[4])
        eq(table.concat(args, "|", 1, 3), "-n|default|--")
        eq(args[5], "target.object")
        eq(args[7], "Spa:Id")
        assert(id == 71 or id == 72)
        assert(args[6] == "-1" or args[6] == "1041", "target is the sink serial, never its graph ID")
        if id == fail then return { success = false } end
        moves += 1
        if not unchanged then routes[id] = args[6] == "-1" and 40 or 41 end
        return { success = true }
    end
    eq(program, "wpctl")
    if args[1] == "status" then return { success = true, stdout = graph() } end
    if args[1] == "get-volume" then return { success = true, stdout = "Volume: 0.75" } end
    eq(args[1], "inspect")
    local id = tonumber(args[2])
    local class = id < 50 and "Audio/Sink" or "Stream/Output/Audio"
    local name = wrong_name and id == 71 and "Other" or names[id]
    return { success = true, stdout = string.format('  * media.class = "%s"\n  * object.serial = "%d"\n  * node.description = "%s"\n    node.dont-move = "%s"\n',
        class, id + 1000, name, tostring(pinned and id == 71)) }
end
start({})
eq(#state.streams, 4)
eq(state.streams[1].playback, true)
eq(state.streams[2].output_id, 41)
eq(state.streams[3].playback, nil)
eq(#execs, 5, "reading routes adds no commands during polling")
payload_value = { stream_ids = { 71, 72 }, sink_id = 41 }
eq(on_command_set_output({}).ok, true)
eq(state.streams[1].output_id, 41)
eq(state.streams[2].output_id, 41)
payload_value.sink_id = 0
eq(on_command_set_output({}).ok, true)
eq(state.streams[1].output_id, 40)
eq(state.streams[2].output_id, 40)
eq(moves, 4)
payload_value.sink_id = 42
eq(on_command_set_output({}).error, "invalid_sink")
payload_value.sink_id = 41
for _, ids in ipairs({ {}, { 73 }, { 71, 71 }, { 9999 }, { 71, 74 } }) do
    payload_value.stream_ids = ids
    eq(on_command_set_output({}).error, "invalid_stream")
end
payload_value.stream_ids = { 71, 72 }
wrong_name = true
eq(on_command_set_output({}).error, "route_failed")
wrong_name, pinned = false, true
eq(on_command_set_output({}).error, "route_failed")
eq(moves, 4)
pinned, fail = false, 72
eq(on_command_set_output({}).error, "partial")
eq(moves, 5)
fail, unchanged = nil, true
eq(on_command_set_output({}).error, "unconfirmed")
allowed = false
on_stream_batch({}, "pipewire", {}, 1)
on_poll({})
eq(state.can_route, false)
eq(on_command_set_output({}).error, "not_permitted")
eq(moves, 7)

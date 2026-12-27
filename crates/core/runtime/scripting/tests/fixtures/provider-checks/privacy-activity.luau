local inspect_allowed, inspect_count, failed = true, 0, false
local more_streams = ""
local input_state, video_state, api, source_name = "paused", "paused", "v4l2", "Camera"
mesh.pipewire_subscribe = function(options)
    eq(options.state_changes, true)
    return { id = 4 }
end
mesh.service.can_exec = function(_, args) return args[1] ~= "inspect" or inspect_allowed end
function on_exec(program, args)
    eq(program, "wpctl")
    if args[1] == "get-volume" then return { success = true, stdout = "Volume: 0.75" } end
    if args[1] == "inspect" then
        inspect_count += 1
        eq(args[2], "81")
        return { success = true, stdout = string.format([[
  * media.class = "Video/Source"
  * node.description = "%s"
    device.api = "%s"
]], source_name, api) }
    end
    eq(args[1], "status")
    return { success = not failed, stdout = string.format([[
Audio
 ├─ Sinks:
 │  *   41. Mock Speakers                       [vol: 1.00]
 ├─ Sources:
 │      46. Mock Microphone                     [vol: 1.00]
 ├─ Filters:
 └─ Streams:
        52. pw-cat
             54. input_FL        < Mock Microphone:capture_FL	[%s]
             55. monitor_FL
             56. input_FR        < Mock Microphone:capture_FR	[%s]
             57. monitor_FR
        53. pw-cat
             60. output_FL       > Mock Speakers:playback_FL	[active]
             61. output_FR       > Mock Speakers:playback_FR	[active]
        62. Monitor
             63. input_FL        < Mock Speakers:monitor_FL	[active]
%s
Video
 ├─ Sources:
 │  *   81. Camera
 ├─ Filters:
 └─ Streams:
        82. Meeting
             83. in_0            < Camera:capture_1	[%s]
             84. in_1            < Camera:capture_2	[%s]
Settings
]], input_state, input_state, more_streams, video_state, video_state) }
end
start({})
eq(state.privacy_indicators, true)
eq(state.microphone_active, false, "output playback and monitoring are not microphone capture")
eq(state.camera_active, false)
eq(#state.streams, 1, "paused capture is not an output stream")
eq(state.streams[1].id, 53)
eq(#execs, 2, "no extra command while video is idle")
on_poll({})
eq(#execs, 2)
input_state = "active"
for _ = 1, 1000 do on_stream_batch({}, "pipewire", {}, 4) end
eq(interval, 250)
on_poll({})
eq(#execs, 4, "a burst needs one refresh")
eq(interval, 60000)
eq(state.microphone_active, true)
eq(#state.streams, 1, "the calling app's recording is separate from its playback")
eq(state.streams[1].id, 53)
eq(state.camera_active, false)
eq(inspect_count, 0)
more_streams = [[
        64. Duplex
             65. input_FL        < Mock Microphone:capture_FL [active]
             66. output_FL       > Mock Speakers:playback_FL [active]
        67. Starting
        68. Capture only
             69. input_FL        < Mock Microphone:capture_FL [paused]
]]
on_poll({})
eq(#state.streams, 3)
eq(state.streams[2].id, 64, "keep a duplex node with playback ports")
eq(state.streams[2].playback, true)
eq(state.streams[3].id, 67, "an unlinked stream may still be starting")
more_streams = ""
video_state = "active"
on_poll({})
eq(state.camera_active, true)
eq(inspect_count, 1, "two active links to one camera use one check")
api, input_state = "libcamera", "paused"
on_poll({})
eq(state.microphone_active, false)
eq(state.camera_active, true)
api = "portal"
on_poll({})
eq(state.camera_active, nil, "screen sharing does not identify a camera")
source_name, api = "Replacement", "v4l2"
on_poll({})
eq(state.camera_active, nil, "recycled id")
inspect_allowed, source_name = false, "Camera"
local previous = inspect_count
on_poll({})
eq(inspect_count, previous)
eq(state.camera_active, nil, "missing grant")
inspect_allowed, config_value.privacy_indicators = true, false
on_poll({})
eq(state.privacy_indicators, false)
eq(state.camera_active, true, "indicator preference does not change capture")
failed = true
on_poll({})
eq(state.available, false)
eq(state.camera_active, nil)
eq(state.microphone_active, nil)

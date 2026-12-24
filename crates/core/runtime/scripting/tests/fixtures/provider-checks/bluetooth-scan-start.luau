on_exec = function(_, args)
    if args[1] == "show" then return { success = true, stdout = "Controller AA:AA:AA:AA:AA:AA (public)\n\tAlias: pc\n\tPowered: yes\n\tDiscoverable: no\n\tPairable: yes\n" } end
    return { success = true, stdout = "" }
end
start({}); eq(state.powered, true)
stream_fails = true
local r = on_command_scan({})
eq(r.ok, false); eq(state.scanning, false)
stream_fails = false
r = on_command_scan({}); eq(r.ok, true); eq(state.scanning, true)
on_stream_closed({}, "bluetoothctl", true, stream_seq); eq(state.scanning, false)

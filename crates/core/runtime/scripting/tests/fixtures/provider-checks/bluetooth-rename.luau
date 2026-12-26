local id, adapter = "EA:67:02:11:20:32", "10:20:30:40:50:60"
local controller = "/org/bluez/hci7"
local path = controller .. "/dev_EA_67_02_11_20_32"
local alias, paired, allow, failed, unchanged = "Studio", true, true, false, false
local address = adapter
mesh.service.has_capability = function(grant) return grant:sub(1, 26) == "dbus.read:system:org.bluez" end
mesh.service.can_exec = function(program) return allow and program == "busctl" end
local function reply(data)
    local fields = {}
    for key, value in pairs(data) do fields[key] = { value = value } end
    return { success = true, body = { { value = fields } } }
end
function on_dbus(bus, call)
    eq(bus, "system")
    eq(call.destination, "org.bluez")
    if call.member == "Introspect" then
        local children = call.path == "/org/bluez" and '<node name="hci7"/>' or '<node name="dev_EA_67_02_11_20_32"/>'
        return { success = true, body = { { value = "<node>" .. children .. "</node>" } } }
    end
    if call.path == controller then return reply({ Powered = true, Alias = "Notebook", Address = address }) end
    if call.path == path then return reply({ Address = id, Adapter = controller, Paired = paired, Alias = alias }) end
    return { success = false }
end
function on_exec(program, args)
    eq(program, "busctl")
    eq(table.concat(args, "|", 1, 8), "--system|--|set-property|org.bluez|" .. path .. "|org.bluez.Device1|Alias|s")
    eq(#args, 9)
    if not failed and not unchanged then alias = args[9] end
    return { success = not failed }
end
start({})
eq(state.can_rename_device, true)
eq(state.paired_devices[1].name, "Studio")
for _, bad in ipairs({ "", "  ", "x\ny", string.rep("a", 65), string.char(0xff), string.char(0) }) do
    payload_value = { id = id, name = bad }
    eq(on_command_set_device_name({}).error, "invalid_name")
end
for _, bad in ipairs({ "--help", "../hci0", "00:00:00:00:00:00" }) do
    payload_value = { id = bad, name = "Desk" }
    eq(on_command_set_device_name({}).error, "device_unavailable")
end
payload_value = { id = id, name = "  Žlté slúchadlá  " }
paired = false
eq(on_command_set_device_name({}).error, "device_unavailable")
paired, address = true, "00:00:00:00:00:00"
eq(on_command_set_device_name({}).error, "device_unavailable")
eq(#execs, 0)
address = adapter
eq(on_command_set_device_name({}).ok, true)
eq(state.paired_devices[1].name, "Žlté slúchadlá")
eq(state.adapter_name, "Notebook")
payload_value.name = "Desk"
failed = true
eq(on_command_set_device_name({}).error, "rename_failed")
failed, unchanged = false, true
eq(on_command_set_device_name({}).error, "rename_failed", "verify the name after writing")
allow = false
on_poll({})
eq(state.can_rename_device, false)
eq(on_command_set_device_name({}).error, "not_permitted")
eq(#execs, 3)

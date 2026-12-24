local function v(x) return { value = x } end
local function ap(bytes, strength, mac)
    return { Ssid = v(bytes), Strength = v(strength), HwAddress = v(mac), Flags = v(1), RsnFlags = v(0x100), WpaFlags = v(0), Frequency = v(2412), MaxBitrate = v(54000) }
end
objects = {
    ["/org/freedesktop/NetworkManager"] = { Devices = v({ "/wl" }), WirelessEnabled = v(true), Connectivity = v(4) },
    ["/wl"] = { DeviceType = v(2), State = v(100), Interface = v("wlan0"), AccessPoints = v({ "/1", "/2", "/3", "/4" }), ActiveAccessPoint = v("/3") },
    ["/1"] = ap({ 0xFF, 0xFE }, 50, "AA:01"), ["/2"] = ap({ 0xC3 }, 40, "AA:02"),
    ["/3"] = ap({ 72, 111, 109, 101 }, 70, "AA:03"),
    ["/4"] = ap({ 99, 97, 102, 0xE9, 33, 0xC3, 0xA9 }, 30, "AA:04"),
}
on_dbus = function(_, call) return { success = true, body = { { value = objects[call.path] } } } end
start({ storage = {} })
check_utf8(state)
local names = {}
for _, n in ipairs(state.networks) do names[#names + 1] = n.ssid end
eq(table.concat(names, "|"), "Home|\\xFF\\xFE|\\xC3|caf\\xE9!é")
payload_value = { id = names[2], ssid = names[2] }
execs = {}
assert(on_command_connect({}).ok)
eq(execs[1], "nmcli device wifi connect AA:01")
payload_value = { id = "Home", ssid = "Home" }
execs = {}
on_command_connect({})
eq(execs[1], "nmcli device wifi connect Home")

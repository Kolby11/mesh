local function v(x) return { value = x } end
local function ap(name, wpa, rsn, flags) return { Ssid = v({ string.byte(name, 1, -1) }), Strength = v(50), HwAddress = v("AA"), Flags = v(flags), RsnFlags = v(rsn), WpaFlags = v(wpa), Frequency = v(2412), MaxBitrate = v(54000) } end
objects = {
    ["/org/freedesktop/NetworkManager"] = { Devices = v({ "/wl" }) },
    ["/wl"] = { DeviceType = v(2), AccessPoints = v({ "/1", "/2", "/3", "/4", "/5", "/6" }), ActiveAccessPoint = v("/") },
    ["/1"] = ap("New", 0, 0x100, 1), ["/2"] = ap("Known", 0, 0x500, 1), ["/3"] = ap("Six", 0, 0x400, 1),
    ["/4"] = ap("Corp", 0, 0x200, 1), ["/5"] = ap("Old", 0, 0, 1), ["/6"] = ap("Cafe", 0, 0, 0),
}
saved = { ["/s/1"] = {
    connection = { id = { signature = "s", value = "Known" }, uuid = { signature = "s", value = "U-1" }, autoconnect = { signature = "b", value = false } },
    ["802-11-wireless"] = { ssid = { signature = "ay", value = { string.byte("Known", 1, -1) } } },
    ["802-11-wireless-security"] = { ["key-mgmt"] = { signature = "s", value = "wpa-psk" } },
} }
writes, denied = {}, false
on_dbus = function(_, call)
    if call.member == "GetAll" then return { success = true, body = { { value = objects[call.path] } } } end
    if denied then return { success = false, body = {}, error = "missing capability dbus.call" } end
    if call.member == "ListConnections" then local l = {}; for k in pairs(saved) do l[#l + 1] = k end; return { success = true, body = { { value = l } } } end
    if call.member == "GetSettings" then return { success = true, body = { { value = saved[call.path] } } } end
    writes[#writes + 1] = call
    return { success = true, body = {} }
end
on_exec = function(_, args) if args[3] == "DEVICE,TYPE,STATE" or args[2] == "-f" then return { success = true, stdout = "wlan0:wifi:disconnected" } end return { success = true, stdout = "", stderr = "" } end
start({ storage = {} })
local SECRET = "hunter2hunter2"
local function join(ssid)
    writes, execs = {}, {}
    payload_value = { ssid = ssid, password = SECRET }
    local result = on_command_connect({})
    for _, argv in ipairs(execs) do assert(not argv:find(SECRET, 1, true), "passphrase in argv: " .. argv) end
    return result, writes[1]
end
local r, w = join("New")
assert(r.ok); eq(w.member, "AddConnection"); eq(w.signature, "a{sa{sv}}")
local p = w.args[1]
eq(p["802-11-wireless-security"].psk.value, SECRET); eq(p["802-11-wireless-security"]["key-mgmt"].value, "wpa-psk")
assert(p.connection.uuid.value:match("^%x+%-%x%x%x%x%-4%x%x%x%-[89ab]%x%x%x%-%x+$") and #p.connection.uuid.value == 36)
eq(execs[1], "nmcli connection up uuid " .. p.connection.uuid.value)
r, w = join("Known")
eq(w.member, "Update"); eq(w.path, "/s/1"); eq(w.args[1].connection.autoconnect.value, false, "other settings kept")
eq(execs[1], "nmcli connection up uuid U-1")
r, w = join("Six"); eq(w.args[1]["802-11-wireless-security"]["key-mgmt"].value, "sae")
r, w = join("Old"); eq(w.args[1]["802-11-wireless-security"]["wep-key0"].value, SECRET)
r, w = join("Corp"); assert(not r.ok and not w)
r, w = join("Gone"); assert(not r.ok and not w)
r, w = join("Cafe"); assert(not w); eq(execs[1], "nmcli device wifi connect Cafe")
writes, execs = {}, {}
payload_value = { enabled = true, ssid = "Desk", password = SECRET }
assert(on_command_set_hotspot({}).ok)
for _, argv in ipairs(execs) do assert(not argv:find(SECRET, 1, true), "passphrase in argv: " .. argv) end
p = writes[1].args[1]
eq(p["802-11-wireless"].mode.value, "ap"); eq(p.connection["interface-name"].value, "wlan0"); eq(p.ipv4.method.value, "shared")
eq(string.char(table.unpack(p["802-11-wireless"].ssid.value)), "Desk")
denied = true
r = join("New"); eq(r.ok, false); eq(r.error, "missing capability dbus.call")

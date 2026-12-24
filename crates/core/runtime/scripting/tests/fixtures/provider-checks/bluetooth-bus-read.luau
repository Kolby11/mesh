bulk, down = true, false
mesh.service.has_capability = function(c) return bulk and c:sub(1, 26) == "dbus.read:system:org.bluez"  end
local function props(t) local o = {}; for k, v in pairs(t) do o[k] = { signature = "?", value = v } end; return o end
local function id(i) return string.format("00:00:00:00:00:%02X", i) end
objects = { ["/org/bluez/hci0"] = { ["org.bluez.Adapter1"] = props({ Address = "AA:AA:AA:AA:AA:AA", Alias = "pc", Powered = true, Discoverable = false, Pairable = true }) } }
info = {}
for i = 1, 28 do
    local d = { Address = id(i), Alias = "dev" .. i, Icon = "audio-headset", Paired = i <= 2, Connected = i == 1, Trusted = i == 1, Blocked = false, Adapter = "/org/bluez/hci0", Modalias = "usb:v054Cp0DF0d0100" }
    if i > 2 then d.RSSI = -40 - i end
    if i == 28 then d.Alias = "00-00-00-00-00-1C" end
    objects[string.format("/org/bluez/hci0/dev_%02d", i)] = { ["org.bluez.Device1"] = props(d), ["org.bluez.Battery1"] = i == 1 and props({ Percentage = 80 }) or nil }
    local function yn(b) return b and "yes" or "no" end
    info[d.Address] = d; d.text = "\tIcon: audio-headset\n\tPaired: " .. yn(d.Paired) .. "\n\tTrusted: " .. yn(d.Trusted) .. "\n\tBlocked: no\n\tConnected: " .. yn(d.Connected) .. "\n\tModalias: " .. d.Modalias .. "\n"
        .. (d.RSSI and string.format("\tRSSI: 0xffff (%d)\n", d.RSSI) or "") .. (i == 1 and "\tBattery Percentage: 0x50 (80)\n" or "")
end
on_dbus = function(_, call)
    calls = (calls or 0) + 1
    if down then return { success = false, body = {}, error = "no bluez" } end
    if call.member == "Introspect" then
        local xml = "<node>"
        for path in pairs(objects) do local n = path:match("^" .. call.path .. "/([^/]+)$"); if n then xml ..= '<node name="' .. n .. '"/>' end end
        return { success = true, body = { { value = xml .. '<node name="other"/></node>' } } }
    end
    local values = objects[call.path] and objects[call.path][call.args[1]]
    return values and { success = true, body = { { value = values } } } or { success = false, body = {}, error = "gone" }
end
on_exec = function(_, a)
    if a[1] == "show" then return { success = true, stdout = "Controller AA:AA:AA:AA:AA:AA (public)\n\tAlias: pc\n\tPowered: yes\n\tDiscoverable: no\n\tPairable: yes\n" } end
    if a[1] == "info" then return { success = true, stdout = info[a[2]].text } end
    if a[1] == "devices" then
        local out = {}
        for i = 1, 28 do local d = info[id(i)]; if not a[2] or d.Paired then out[#out + 1] = "Device " .. d.Address .. " " .. d.Alias end end
        return { success = true, stdout = table.concat(out, "\n") }
    end
    return { success = true, stdout = "" }
end
function dump(v) if type(v) ~= "table" then return tostring(v) end; local k, o = {}, {}; for x in pairs(v) do k[#k + 1] = x end; table.sort(k, function(a, b) return tostring(a) < tostring(b) end); for _, x in ipairs(k) do o[#o + 1] = tostring(x) .. "=" .. dump(v[x]) end; return "{" .. table.concat(o, ",") .. "}" end
start({}); local bus = dump(state)
eq(#execs, 0); eq(state.paired_devices[1].battery, 80); eq(state.paired_devices[1].vendor_id, "054C")
bulk = false; on_poll({})
bulk, down = true, true; on_poll({}); eq(state.available, false)

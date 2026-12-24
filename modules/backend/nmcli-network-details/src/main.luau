-- Wi-Fi details, saved connections, VPN and hotspot through nmcli.
--
-- Terse output is read with `-e yes`, so `:` inside a field arrives as `\:`.
-- Names that reach nmcli as arguments are rejected when they could be read
-- as options.

state = {
    available = false,
    connection = {
        kind = "none", name = "", ssid = "", bssid = "", frequency_mhz = 0, channel = 0, band = "", security = "",
        signal = 0, rate_mbps = 0, interface = "", mac = "", ip4 = "", gateway = "", dns = "", ip6 = "", mtu = 0, speed_mbps = 0,
    },
    networks = {},
    saved = {},
    hotspot_active = false,
}

local POLL_MS = 10000
-- NetworkManager signals schedule the re-read. Access-point strength and
-- last-seen updates arrive continuously while the radio scans, so they keep
-- the original ten-second cadence; any other change is read promptly.
local IDLE_POLL_MS = 60000
local CHANGE_DELAY_MS = 1500
local NOISE_DELAY_MS = 10000
-- A background scan stamps `LastScan` and the link rate drifts; neither
-- changes what a full re-read would add beyond the scan list.
local NOISE = { Strength = true, LastSeen = true, LastScan = true, Bitrate = true }
local subscription = nil
local pending_ms = nil
local HOTSPOT = "Hotspot"
local SAVED_KINDS = {
    ["802-11-wireless"] = "wifi", ["802-3-ethernet"] = "ethernet", vpn = "vpn", wireguard = "vpn",
}

local function log_warn(message)
    mesh.log.warn("[nmcli-network-details] " .. message)
end

local function split_terse(line)
    local fields, current, i = {}, {}, 1
    while i <= #line do
        local c = line:sub(i, i)
        if c == "\\" then
            current[#current + 1] = line:sub(i + 1, i + 1)
            i = i + 2
        elseif c == ":" then
            fields[#fields + 1] = table.concat(current)
            current = {}
            i = i + 1
        else
            current[#current + 1] = c
            i = i + 1
        end
    end
    fields[#fields + 1] = table.concat(current)
    return fields
end

local function nmcli(args)
    return mesh.exec("nmcli", args)
end

local function safe_arg(value)
    return type(value) == "string" and value ~= "" and value:sub(1, 1) ~= "-" and #value <= 128
end

local function band_of(mhz)
    if mhz <= 0 then return "" end
    if mhz < 3000 then return "2.4 GHz" end
    if mhz < 5925 then return "5 GHz" end
    return "6 GHz"
end

local function security_of(raw)
    raw = raw or ""
    if raw == "" or raw == "--" then return "Open" end
    if raw:find("WPA3", 1, true) then return "WPA3" end
    if raw:find("WPA2", 1, true) then return "WPA2" end
    if raw:find("WPA1", 1, true) then return "WPA" end
    if raw:find("WEP", 1, true) then return "WEP" end
    return raw
end

local function number_of(text)
    return math.floor(tonumber((text or ""):match("[%d%.]+")) or 0)
end

local function read_saved()
    local saved, by_name = {}, {}
    local result = nmcli({ "-t", "-e", "yes", "-f", "NAME,UUID,TYPE,AUTOCONNECT,ACTIVE", "connection", "show" })
    if not result.success then return saved, by_name end
    for line in (result.stdout or ""):gmatch("[^\n]+") do
        local f = split_terse(line)
        local kind = SAVED_KINDS[f[3] or ""]
        if kind and f[1] ~= HOTSPOT then
            local entry = { name = f[1], uuid = f[2], kind = kind, autoconnect = f[4] == "yes", active = f[5] == "yes" }
            saved[#saved + 1] = entry
            by_name[entry.name] = entry
        end
    end
    table.sort(saved, function(a, b)
        if a.active ~= b.active then return a.active end
        return a.name:lower() < b.name:lower()
    end)
    return saved, by_name
end

-- Scan results come from NetworkManager's D-Bus properties: one call per
-- device and access point inside the shell, where `nmcli` would start a
-- process with its own bus connection for every read.
local NM = "org.freedesktop.NetworkManager"
local NM_DEVICE_WIFI = 2
local AP_PRIVACY = 0x1
local KEY_MGMT_PSK = 0x100
local KEY_MGMT_SAE = 0x400

local function properties(path, interface)
    local reply = mesh.dbus_call("system", {
        destination = NM,
        path = path,
        interface = "org.freedesktop.DBus.Properties",
        member = "GetAll",
        signature = "s",
        args = { interface },
    })
    if not reply.success then return nil end
    local values = {}
    for name, entry in pairs(reply.body[1] and reply.body[1].value or {}) do
        values[name] = entry.value
    end
    return values
end

local function channel_of(mhz)
    if mhz == 2484 then return 14 end
    if mhz >= 2412 and mhz < 2484 then return (mhz - 2407) // 5 end
    if mhz >= 5955 then return (mhz - 5950) // 5 end
    if mhz >= 5000 then return (mhz - 5000) // 5 end
    return 0
end

-- NetworkManager's key-mgmt for joining with a password: nil for an open
-- network, "" when a password alone cannot join it (enterprise).
local function ap_key_mgmt(point)
    local rsn = tonumber(point.RsnFlags) or 0
    local flags = bit32.bor(rsn, tonumber(point.WpaFlags) or 0)
    if bit32.band(flags, KEY_MGMT_PSK) ~= 0 then return "wpa-psk" end
    if bit32.band(rsn, KEY_MGMT_SAE) ~= 0 then return "sae" end
    if flags ~= 0 then return "" end
    if bit32.band(tonumber(point.Flags) or 0, AP_PRIVACY) ~= 0 then return "none" end
    return nil
end

local function ap_security(point)
    local rsn = tonumber(point.RsnFlags) or 0
    local wpa = tonumber(point.WpaFlags) or 0
    if bit32.band(rsn, KEY_MGMT_SAE) ~= 0 then return "WPA3" end
    if rsn ~= 0 then return "WPA2" end
    if wpa ~= 0 then return "WPA" end
    if bit32.band(tonumber(point.Flags) or 0, AP_PRIVACY) ~= 0 then return "WEP" end
    return "Open"
end

-- SSIDs are arbitrary bytes, and one string that is not UTF-8 fails the whole
-- state snapshot. Each invalid byte becomes a literal `\xNN`, which keeps
-- different names different.
local function ssid_text(bytes)
    if type(bytes) ~= "table" or #bytes == 0 then
        return ""
    end
    local raw = string.char(table.unpack(bytes))
    local parts, from = {}, 1
    while true do
        local length, invalid = utf8.len(raw, from)
        if length then
            parts[#parts + 1] = raw:sub(from)
            return table.concat(parts), #parts > 1
        end
        parts[#parts + 1] = raw:sub(from, invalid - 1) .. string.format("\\x%02X", raw:byte(invalid))
        from = invalid + 1
    end
end

-- nmcli cannot be given an escaped name; it also accepts an access point's
-- hardware address.
local escaped_address = {}
-- What joining a visible network needs, by name: its raw SSID and key-mgmt.
local join_details = {}

-- Access points of every Wi-Fi device, or nil when the bus cannot be read.
local function bus_access_points(by_name)
    local manager = properties("/org/freedesktop/NetworkManager", NM)
    if not manager then return nil end
    local entries = {}
    escaped_address = {}
    join_details = {}
    for _, device in ipairs(manager.Devices or {}) do
        local general = properties(device, NM .. ".Device")
        if general and tonumber(general.DeviceType) == NM_DEVICE_WIFI then
            local wireless = properties(device, NM .. ".Device.Wireless") or {}
            for _, path in ipairs(wireless.AccessPoints or {}) do
                local point = properties(path, NM .. ".AccessPoint")
                local ssid, escaped = ssid_text(point and point.Ssid)
                if ssid ~= "" then
                    local mhz = tonumber(point.Frequency) or 0
                    local known = join_details[ssid]
                    if not known or known.key_mgmt ~= "wpa-psk" then
                        join_details[ssid] = { ssid = point.Ssid, key_mgmt = ap_key_mgmt(point) }
                    end
                    if escaped then escaped_address[ssid] = point.HwAddress end
                    entries[#entries + 1] = {
                        ssid = ssid, bssid = point.HwAddress or "",
                        frequency_mhz = mhz, channel = channel_of(mhz), band = band_of(mhz),
                        security = ap_security(point), signal = tonumber(point.Strength) or 0,
                        rate_mbps = (tonumber(point.MaxBitrate) or 0) // 1000,
                        saved = by_name[ssid] ~= nil,
                        active = path == wireless.ActiveAccessPoint,
                    }
                end
            end
        end
    end
    return entries
end

local function nmcli_access_points(by_name)
    local entries = {}
    local result = nmcli({ "-t", "-e", "yes", "-f", "IN-USE,SSID,BSSID,CHAN,FREQ,RATE,SIGNAL,SECURITY", "device", "wifi", "list", "--rescan", "no" })
    if not result.success then return entries end
    for line in (result.stdout or ""):gmatch("[^\n]+") do
        local f = split_terse(line)
        local ssid = f[2] or ""
        if ssid ~= "" then
            local mhz = number_of(f[5])
            entries[#entries + 1] = {
                ssid = ssid, bssid = f[3] or "", frequency_mhz = mhz, channel = number_of(f[4]), band = band_of(mhz),
                security = security_of(f[8]), signal = number_of(f[7]), rate_mbps = number_of(f[6]),
                saved = by_name[ssid] ~= nil, active = f[1] == "*",
            }
        end
    end
    return entries
end

local function read_networks(by_name)
    local networks, seen = {}, {}
    for _, entry in bus_access_points(by_name) or nmcli_access_points(by_name) do
        local index = seen[entry.ssid]
        if not index then
            networks[#networks + 1] = entry
            seen[entry.ssid] = #networks
        elseif entry.active or (not networks[index].active and entry.signal > networks[index].signal) then
            networks[index] = entry
        end
    end
    table.sort(networks, function(a, b)
        if a.active ~= b.active then return a.active end
        if a.signal ~= b.signal then return a.signal > b.signal end
        return a.ssid < b.ssid
    end)
    return networks
end

local function device_status()
    local devices = {}
    local result = nmcli({ "-t", "-f", "DEVICE,TYPE,STATE", "device", "status" })
    if not result.success then return devices end
    for line in (result.stdout or ""):gmatch("[^\n]+") do
        local f = split_terse(line)
        devices[#devices + 1] = { device = f[1], kind = f[2], state = f[3] }
    end
    return devices
end

local function read_connection(networks, hotspot_device)
    local empty = {
        kind = "none", name = "", ssid = "", bssid = "", frequency_mhz = 0, channel = 0, band = "", security = "",
        signal = 0, rate_mbps = 0, interface = "", mac = "", ip4 = "", gateway = "", dns = "", ip6 = "", mtu = 0, speed_mbps = 0,
    }
    local chosen = nil
    for _, d in ipairs(device_status()) do
        if d.state == "connected" and (d.kind == "ethernet" or d.kind == "wifi") then
            if d.device ~= hotspot_device and (chosen == nil or d.kind == "ethernet") then chosen = d end
        end
    end
    if not chosen then return empty end
    local shown = mesh.exec("nmcli", { "-t", "-e", "no", "-f", "GENERAL.HWADDR,GENERAL.MTU,GENERAL.CONNECTION,IP4.ADDRESS,IP4.GATEWAY,IP4.DNS,IP6.ADDRESS,CAPABILITIES.SPEED", "device", "show", chosen.device })
    if not shown.success then return empty end
    local values, dns = {}, {}
    for line in (shown.stdout or ""):gmatch("[^\n]+") do
        local key, value = line:match("^([^:]+):(.*)$")
        if key then
            local base = key:gsub("%[%d+%]$", "")
            if base == "IP4.DNS" then dns[#dns + 1] = value
            elseif values[base] == nil then values[base] = value end
        end
    end
    local connection = {
        kind = chosen.kind, name = values["GENERAL.CONNECTION"] or "", ssid = "", bssid = "", frequency_mhz = 0, channel = 0, band = "",
        security = "", signal = 0, rate_mbps = 0, interface = chosen.device, mac = values["GENERAL.HWADDR"] or "",
        ip4 = values["IP4.ADDRESS"] or "", gateway = values["IP4.GATEWAY"] or "", dns = table.concat(dns, ", "),
        ip6 = values["IP6.ADDRESS"] or "", mtu = number_of(values["GENERAL.MTU"]), speed_mbps = number_of(values["CAPABILITIES.SPEED"]),
    }
    if chosen.kind == "wifi" then
        for _, n in ipairs(networks) do
            if n.active then
                connection.ssid, connection.bssid, connection.frequency_mhz, connection.channel = n.ssid, n.bssid, n.frequency_mhz, n.channel
                connection.band, connection.security, connection.signal, connection.rate_mbps = n.band, n.security, n.signal, n.rate_mbps
            end
        end
    end
    return connection
end

local function refresh()
    local saved, by_name = read_saved()
    local networks = read_networks(by_name)
    local hotspot_device = nil
    local hotspot_active = false
    local listing = nmcli({ "-t", "-e", "yes", "-f", "NAME,DEVICE,ACTIVE", "connection", "show", "--active" })
    if listing.success then
        for line in (listing.stdout or ""):gmatch("[^\n]+") do
            local f = split_terse(line)
            if f[1] == HOTSPOT then hotspot_active = true; hotspot_device = f[2] end
        end
    end
    state = {
        available = true,
        connection = read_connection(networks, hotspot_device),
        networks = networks,
        saved = saved,
        hotspot_active = hotspot_active,
    }
end

-- Strength and last-seen changes move only the scan list and the active
-- network's radio fields: one nmcli call instead of a full re-read.
local function refresh_scan()
    local by_name = {}
    for _, entry in ipairs(state.saved) do by_name[entry.name] = entry end
    local networks = read_networks(by_name)
    local connection = table.clone(state.connection)
    if connection.kind == "wifi" then
        for _, n in ipairs(networks) do
            if n.active then
                connection.bssid, connection.frequency_mhz, connection.channel = n.bssid, n.frequency_mhz, n.channel
                connection.band, connection.signal, connection.rate_mbps = n.band, n.signal, n.rate_mbps
            end
        end
    end
    state = {
        available = state.available,
        connection = connection,
        networks = networks,
        saved = state.saved,
        hotspot_active = state.hotspot_active,
    }
end

local function finish(result)
    if not result.success then
        log_warn("nmcli failed: " .. (result.stderr or result.stdout or "unknown error"))
    end
    refresh()
    return { ok = result.success, error = result.stderr }
end

local function subscribe()
    subscription = mesh.dbus_subscribe("system", {
        sender = "org.freedesktop.NetworkManager",
        path_namespace = "/org/freedesktop/NetworkManager",
    }) or nil
    mesh.service.set_poll_interval(subscription and IDLE_POLL_MS or POLL_MS)
end

-- Nothing reads the details while no surface shows them: drop the signal
-- subscription, and core stops polling until a consumer returns.
local function unsubscribe()
    if subscription then mesh.close_stream(subscription) end
    subscription = nil
    pending_ms = nil
end

function start(self)
    if not mesh.service.has_consumers() then return end
    subscribe()
    refresh()
end

-- Core polls right after a consumer arrives, which refreshes the state.
function on_demand(self, active)
    if active then
        if subscription == nil then subscribe() end
    else
        unsubscribe()
    end
end

function on_poll(self)
    if pending_ms == NOISE_DELAY_MS and state.available then
        refresh_scan()
    else
        refresh()
    end
    if pending_ms ~= nil then
        pending_ms = nil
        mesh.service.set_poll_interval(IDLE_POLL_MS)
    end
end

local function delay_for(line)
    local ok, signal = pcall(mesh.json.decode, line)
    if not ok or type(signal) ~= "table" or signal.member ~= "PropertiesChanged" then
        return CHANGE_DELAY_MS
    end
    local fields = signal.body or {}
    for key in pairs(fields[2] and fields[2].value or {}) do
        if not NOISE[key] then return CHANGE_DELAY_MS end
    end
    for _, key in ipairs(fields[3] and fields[3].value or {}) do
        if not NOISE[key] then return CHANGE_DELAY_MS end
    end
    return NOISE_DELAY_MS
end

function on_stream_batch(self, program, lines, id)
    if not subscription or id ~= subscription.id or pending_ms == CHANGE_DELAY_MS then return end
    for _, line in lines do
        local delay = delay_for(line)
        if pending_ms == nil or delay < pending_ms then
            pending_ms = delay
            mesh.service.set_poll_interval(delay)
        end
        if delay == CHANGE_DELAY_MS then return end
    end
end

function on_stream_closed(self, program, _success, id)
    if subscription and id == subscription.id then
        subscription = nil
        pending_ms = nil
        mesh.service.set_poll_interval(POLL_MS)
    end
end

function on_command_refresh(self)
    return finish(nmcli({ "device", "wifi", "rescan" }))
end

-- Profiles that carry a passphrase are written over D-Bus: every local user
-- can read the arguments of a running nmcli.
local SETTINGS = NM .. ".Settings"
local SETTINGS_PATH = "/org/freedesktop/NetworkManager/Settings"
local PROFILE = "a{sa{sv}}"

local function settings_call(path, interface, member, signature, args)
    return mesh.dbus_call("system", {
        destination = NM, path = path, interface = interface, member = member,
        signature = signature, args = args,
    })
end

local function variant(signature, value)
    return { signature = signature, value = value }
end

local function setting(profile, group, key)
    local entry = profile[group] and profile[group][key]
    return entry and entry.value
end

local function same_bytes(a, b)
    return type(a) == "table" and #a == #b and table.concat(a, ",") == table.concat(b, ",")
end

-- The first saved Wi-Fi profile `matches` accepts, with its object path.
local function find_wifi_profile(matches)
    local listed = settings_call(SETTINGS_PATH, SETTINGS, "ListConnections")
    if not listed.success then return nil, nil, listed.error end
    for _, path in ipairs(listed.body[1].value) do
        local reply = settings_call(path, SETTINGS .. ".Connection", "GetSettings")
        local profile = reply.success and reply.body[1].value
        if profile and profile["802-11-wireless"] and matches(profile) then
            return path, profile
        end
    end
    return nil, nil, nil
end

local function new_uuid()
    return (("xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx"):gsub("[xy]", function(kind)
        return string.format("%x", kind == "x" and math.random(0, 15) or math.random(8, 11))
    end))
end

-- Updates the profile at `path`, or adds it when there is none, then brings it
-- up. nmcli waits for the activation and reports why it failed.
local function save_and_activate(path, profile)
    local saved
    if path then
        saved = settings_call(path, SETTINGS .. ".Connection", "Update", PROFILE, { profile })
    else
        saved = settings_call(SETTINGS_PATH, SETTINGS, "AddConnection", PROFILE, { profile })
    end
    if not saved.success then return finish({ success = false, stderr = saved.error }) end
    return finish(nmcli({ "connection", "up", "uuid", setting(profile, "connection", "uuid") }))
end

local function join_with_password(target, name, password)
    local path, profile, failure = find_wifi_profile(function(candidate)
        local mode = setting(candidate, "802-11-wireless", "mode")
        return (mode == nil or mode == "infrastructure")
            and same_bytes(setting(candidate, "802-11-wireless", "ssid"), target.ssid)
    end)
    if failure then return finish({ success = false, stderr = failure }) end
    profile = profile or {
        connection = {
            id = variant("s", name), uuid = variant("s", new_uuid()), type = variant("s", "802-11-wireless"),
        },
        ["802-11-wireless"] = { ssid = variant("ay", target.ssid), mode = variant("s", "infrastructure") },
        ipv4 = { method = variant("s", "auto") },
        ipv6 = { method = variant("s", "auto") },
    }
    profile["802-11-wireless-security"] = {
        ["key-mgmt"] = variant("s", target.key_mgmt),
        [target.key_mgmt == "none" and "wep-key0" or "psk"] = variant("s", password),
    }
    return save_and_activate(path, profile)
end

function on_command_connect(self)
    local payload = mesh.service.payload()
    local ssid = payload.ssid
    if not safe_arg(ssid) then return { ok = false, error = "invalid network name" } end
    local password = tostring(payload.password or "")
    if password ~= "" then
        local target = join_details[ssid]
        if not target then return { ok = false, error = "the network is not in range" } end
        if target.key_mgmt == "" then
            return { ok = false, error = "this network needs more than a password" }
        end
        if target.key_mgmt then return join_with_password(target, ssid, password) end
    end
    return finish(nmcli({ "device", "wifi", "connect", escaped_address[ssid] or ssid }))
end

function on_command_disconnect(self)
    local device = state.connection.interface
    if not safe_arg(device) then return { ok = false, error = "not connected" } end
    return finish(nmcli({ "device", "disconnect", device }))
end

function on_command_forget(self)
    local name = mesh.service.payload().name
    if not safe_arg(name) then return { ok = false, error = "invalid name" } end
    return finish(nmcli({ "connection", "delete", "id", name }))
end

function on_command_set_autoconnect(self)
    local payload = mesh.service.payload()
    if not safe_arg(payload.name) then return { ok = false, error = "invalid name" } end
    return finish(nmcli({ "connection", "modify", "id", payload.name, "connection.autoconnect", payload.enabled == true and "yes" or "no" }))
end

function on_command_connection_up(self)
    local name = mesh.service.payload().name
    if not safe_arg(name) then return { ok = false, error = "invalid name" } end
    return finish(nmcli({ "connection", "up", "id", name }))
end

function on_command_connection_down(self)
    local name = mesh.service.payload().name
    if not safe_arg(name) then return { ok = false, error = "invalid name" } end
    return finish(nmcli({ "connection", "down", "id", name }))
end

function on_command_set_hotspot(self)
    local payload = mesh.service.payload()
    if payload.enabled ~= true then
        return finish(nmcli({ "connection", "down", HOTSPOT }))
    end
    local ssid, password = payload.ssid, tostring(payload.password or "")
    if not safe_arg(ssid) or #password < 8 then
        return { ok = false, error = "a name and a password of at least 8 characters are required" }
    end
    local wifi = nil
    for _, d in ipairs(device_status()) do
        if d.kind == "wifi" then wifi = d.device; break end
    end
    if not safe_arg(wifi) then return { ok = false, error = "no Wi-Fi device" } end
    local path, profile, failure = find_wifi_profile(function(candidate)
        return setting(candidate, "connection", "id") == HOTSPOT
            and setting(candidate, "802-11-wireless", "mode") == "ap"
    end)
    if failure then return finish({ success = false, stderr = failure }) end
    profile = profile or {
        connection = {
            id = variant("s", HOTSPOT), uuid = variant("s", new_uuid()), type = variant("s", "802-11-wireless"),
            autoconnect = variant("b", false),
        },
        ["802-11-wireless"] = { mode = variant("s", "ap") },
        ipv4 = { method = variant("s", "shared") },
        ipv6 = { method = variant("s", "ignore") },
    }
    profile.connection["interface-name"] = variant("s", wifi)
    profile["802-11-wireless"].ssid = variant("ay", { string.byte(ssid, 1, -1) })
    profile["802-11-wireless-security"] = {
        ["key-mgmt"] = variant("s", "wpa-psk"), psk = variant("s", password),
        proto = variant("as", { "rsn" }), pairwise = variant("as", { "ccmp" }), group = variant("as", { "ccmp" }),
    }
    return save_and_activate(path, profile)
end

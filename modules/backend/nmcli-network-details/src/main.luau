-- Wi-Fi details, saved connections, VPN and hotspot through nmcli.
--
-- Terse output is read with `-e yes`, so `:` inside a field arrives as `\:`.
-- Names that reach nmcli as arguments are rejected when they could be read
-- as options.

local function no_connection()
    return {
        kind = "none", name = "", ssid = "", bssid = "", frequency_mhz = 0, channel = 0, band = "", security = "",
        signal = 0, rate_mbps = 0, interface = "", mac = "", ip4 = "", gateway = "", dns = "", ip6 = "", mtu = 0, speed_mbps = 0,
    }
end

local function unavailable()
    return {
        available = false, connection = no_connection(), networks = {}, saved = {},
        hotspot_active = false, can_configure_ipv4 = false,
    }
end

state = unavailable()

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
-- nmcli gives up on an activation after 90 s and reports why.
local ACTIVATION_TIMEOUT_MS = 100000
local HOTSPOT = "MESH Hotspot"
-- The profile `nmcli device wifi hotspot` creates.
local PLAIN_HOTSPOT = "Hotspot"
local HOTSPOT_SECRET = "802-11-wireless-security.psk"
local NOT_PERMITTED = "sending Wi-Fi passwords to nmcli is not permitted; review this module's permissions"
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

local function activate(args)
    return mesh.exec("nmcli", args, { timeout_ms = ACTIVATION_TIMEOUT_MS })
end

local function is_hotspot(name)
    return name == HOTSPOT or name == PLAIN_HOTSPOT
end

-- A passphrase goes through a pipe: every local user can read a process's
-- arguments. Where only the older grants with the passphrase in the arguments
-- are approved, `plain_args` keeps Wi-Fi working until the user reviews them.
-- nmcli can repeat its input in its output, plain or escaped, so none of that
-- text is returned.
local function nmcli_with_secret(args, input, plain_args)
    local result
    if mesh.service.can_exec("nmcli", args, { stdin = true }) then
        result = mesh.exec("nmcli", args, { stdin = input, timeout_ms = ACTIVATION_TIMEOUT_MS })
    elseif plain_args and mesh.service.can_exec("nmcli", plain_args) then
        log_warn("a Wi-Fi password is passed to nmcli in its arguments; approve this module's exec.stdin permissions")
        result = activate(plain_args)
    else
        return { success = false, stdout = "", stderr = NOT_PERMITTED }
    end
    local message = ""
    if not result.success then
        message = result.stderr:find("Secrets were required", 1, true) and "wrong password"
            or "nmcli failed with code " .. tostring(result.code or "unknown")
    end
    return { success = result.success, stdout = "", stderr = message }
end

-- nmcli reads its secrets as one line.
local function valid_secret(value)
    return #value <= 128 and utf8.len(value) ~= nil and not value:find("%c")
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
    local saved, by_name, hotspot_active = {}, {}, false
    local result = nmcli({ "-t", "-e", "yes", "-f", "NAME,UUID,TYPE,AUTOCONNECT,ACTIVE", "connection", "show" })
    if not result.success then return saved, by_name, false end
    for line in (result.stdout or ""):gmatch("[^\n]+") do
        local f = split_terse(line)
        local kind = SAVED_KINDS[f[3] or ""]
        if is_hotspot(f[1]) then
            hotspot_active = hotspot_active or f[5] == "yes"
        elseif kind then
            local entry = { name = f[1], uuid = f[2], kind = kind, autoconnect = f[4] == "yes", active = f[5] == "yes" }
            saved[#saved + 1] = entry
            by_name[entry.name] = entry
        end
    end
    table.sort(saved, function(a, b)
        if a.active ~= b.active then return a.active end
        return a.name:lower() < b.name:lower()
    end)
    return saved, by_name, hotspot_active
end

-- Scan results come from NetworkManager's D-Bus properties: one call per
-- device and access point inside the shell, where `nmcli` would start a
-- process with its own bus connection for every read.
local NM = "org.freedesktop.NetworkManager"
local NM_DEVICE_WIFI = 2
local AP_PRIVACY = 0x1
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

-- Access points of every Wi-Fi device, or nil when the bus cannot be read.
local function bus_access_points(by_name)
    local manager = properties("/org/freedesktop/NetworkManager", NM)
    if not manager then return nil end
    local entries = {}
    escaped_address = {}
    for _, device in ipairs(manager.Devices or {}) do
        local general = properties(device, NM .. ".Device")
        if general and tonumber(general.DeviceType) == NM_DEVICE_WIFI then
            local wireless = properties(device, NM .. ".Device.Wireless") or {}
            for _, path in ipairs(wireless.AccessPoints or {}) do
                local point = properties(path, NM .. ".AccessPoint")
                local ssid, escaped = ssid_text(point and point.Ssid)
                if ssid ~= "" then
                    local mhz = tonumber(point.Frequency) or 0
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

-- Also returns whether NetworkManager answered.
local function device_status()
    local devices = {}
    local result = nmcli({ "-t", "-f", "DEVICE,TYPE,STATE", "device", "status" })
    if not result.success then return devices, false end
    for line in (result.stdout or ""):gmatch("[^\n]+") do
        local f = split_terse(line)
        devices[#devices + 1] = { device = f[1], kind = f[2], state = f[3] }
    end
    return devices, true
end

local function read_device(device)
    local shown = nmcli({ "-t", "-e", "no", "-f", "GENERAL.HWADDR,GENERAL.MTU,GENERAL.CONNECTION,IP4.ADDRESS,IP4.GATEWAY,IP4.DNS,IP6.ADDRESS,CAPABILITIES.SPEED", "device", "show", device })
    if not shown.success then return nil end
    local values, dns = {}, {}
    for line in (shown.stdout or ""):gmatch("[^\n]+") do
        local key, value = line:match("^([^:]+):(.*)$")
        if key then
            local base = key:gsub("%[%d+%]$", "")
            if base == "IP4.DNS" then dns[#dns + 1] = value
            elseif values[base] == nil then values[base] = value end
        end
    end
    return values, dns
end

local function read_connection(networks, devices)
    local connected = {}
    for _, d in ipairs(devices) do
        if d.state == "connected" and d.kind == "ethernet" then table.insert(connected, 1, d) end
        if d.state == "connected" and d.kind == "wifi" then connected[#connected + 1] = d end
    end
    local chosen, values, dns = nil, nil, nil
    for _, d in ipairs(connected) do
        values, dns = read_device(d.device)
        if values and not is_hotspot(values["GENERAL.CONNECTION"]) then
            chosen = d
            break
        end
    end
    if not chosen then return no_connection() end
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

local PROFILE_FIELDS = "connection.type,ipv4.method,ipv4.addresses,ipv4.gateway,ipv4.dns,ipv4.ignore-auto-dns,connection.metered"

local function read_args(uuid)
    return { "-t", "-e", "no", "-f", PROFILE_FIELDS, "connection", "show", "uuid", uuid }
end

local function write_args(uuid, profile)
    return {
        "connection", "modify", "uuid", uuid,
        "ipv4.method", profile.method, "ipv4.addresses", profile.addresses, "ipv4.gateway", profile.gateway,
        "ipv4.dns", profile.dns, "ipv4.ignore-auto-dns", profile.ignore_auto_dns and "yes" or "no",
        "connection.metered", profile.metered,
    }
end

local function can_configure_ipv4()
    local probe = "00000000-0000-0000-0000-000000000000"
    return mesh.service.can_exec("nmcli", read_args(probe))
        and mesh.service.can_exec("nmcli", write_args(probe, { method = "auto", addresses = "", gateway = "", dns = "", metered = "unknown" }))
end

local function profile_kind(uuid)
    if type(uuid) ~= "string" or #uuid ~= 36 or not uuid:match("^%x%x%x%x%x%x%x%x%-%x%x%x%x%-%x%x%x%x%-%x%x%x%x%-%x+$") then return nil end
    for _, saved in ipairs(state.saved) do
        if saved.uuid == uuid and (saved.kind == "wifi" or saved.kind == "ethernet") then return saved.kind end
    end
    return nil
end

local function trim(value)
    return value:match("^%s*(.-)%s*$")
end

local function ipv4(value)
    local a, b, c, d = value:match("^(%d+)%.(%d+)%.(%d+)%.(%d+)$")
    if not a then return false end
    for _, octet in ipairs({ a, b, c, d }) do
        if #octet > 3 or octet:match("^0%d") or tonumber(octet) > 255 then return false end
    end
    return tonumber(a) > 0 and tonumber(a) < 224
end

local function ip_list(value, cidr)
    if type(value) ~= "string" or #value > 1024 or value:find("%c") then return nil end
    if trim(value) == "" then return "" end
    local items, seen = {}, {}
    for part in (value .. ","):gmatch("(.-),") do
        local entry = trim(part)
        local ip = entry
        if cidr then
            local address, prefix = entry:match("^(.+)/([1-9]%d?)$")
            if not prefix or tonumber(prefix) > 32 then return nil end
            ip = address
        end
        if seen[ip] or not ipv4(ip) then return nil end
        seen[ip] = true
        items[#items + 1] = entry
    end
    return table.concat(items, ",")
end

local function validate_profile(input)
    if input.method ~= "auto" and input.method ~= "manual" then return nil, "invalid_method" end
    local addresses = ip_list(input.addresses, true)
    if not addresses or (input.method == "manual" and addresses == "") then return nil, "invalid_addresses" end
    local gateway = type(input.gateway) == "string" and #input.gateway <= 32 and not input.gateway:find("%c") and trim(input.gateway)
    if not gateway or (gateway ~= "" and not ipv4(gateway)) then return nil, "invalid_gateway" end
    local dns = ip_list(input.dns, false)
    if not dns or type(input.ignore_auto_dns) ~= "boolean" then return nil, "invalid_dns" end
    if input.metered ~= "yes" and input.metered ~= "no" and input.metered ~= "unknown" then return nil, "invalid_metered" end
    return {
        method = input.method, addresses = addresses, gateway = gateway,
        dns = dns, ignore_auto_dns = input.ignore_auto_dns, metered = input.metered,
    }
end

-- Read only saved settings. Runtime IP4.* fields can contain DHCP leases
-- that should never become static settings when changing the metered flag.
local function read_ipv4(uuid)
    if not state.can_configure_ipv4 then return { ok = false, error = "not_permitted" } end
    local kind = profile_kind(uuid)
    if not kind then return { ok = false, error = "unavailable" } end
    local result = nmcli(read_args(uuid))
    if not result.success then return { ok = false, error = "unavailable" } end
    local fields = {}
    for line in result.stdout:gmatch("[^\n]+") do
        local key, value = line:match("^([^:]+):(.*)$")
        if not key or fields[key] ~= nil then return { ok = false, error = "unsupported" } end
        fields[key] = value
    end
    if SAVED_KINDS[fields["connection.type"]] ~= kind then return { ok = false, error = "unavailable" } end
    local ignore = fields["ipv4.ignore-auto-dns"]
    if ignore ~= "yes" and ignore ~= "no" then return { ok = false, error = "unsupported" } end
    local profile = validate_profile({
        method = fields["ipv4.method"], addresses = fields["ipv4.addresses"], gateway = fields["ipv4.gateway"],
        dns = fields["ipv4.dns"], ignore_auto_dns = ignore == "yes", metered = fields["connection.metered"],
    })
    -- Reject unsupported methods and extended DNS syntax rather than
    -- flattening them into an incomplete set of editable values.
    if not profile then return { ok = false, error = "unsupported" } end
    profile.revision = table.concat(write_args(uuid, profile), "|")
    return { ok = true, profile = profile }
end

function on_command_read_ipv4(self)
    return read_ipv4(mesh.service.payload().uuid)
end

function on_command_set_ipv4(self)
    local payload = mesh.service.payload()
    local profile, err = validate_profile(payload)
    if not profile then return { ok = false, error = err } end
    local current = read_ipv4(payload.uuid)
    if not current.ok then return current end
    if current.profile.revision ~= payload.revision then return { ok = false, error = "changed" } end
    local result = nmcli(write_args(payload.uuid, profile))
    if not result.success then return { ok = false, error = "write_failed" } end
    -- Do not cycle the active link. A reconnect is under the user's control.
    local saved = read_ipv4(payload.uuid)
    if not saved.ok then return { ok = false, error = "unconfirmed" } end
    for key, value in pairs(profile) do
        if saved.profile[key] ~= value then return { ok = false, error = "unconfirmed" } end
    end
    return saved
end

local function refresh()
    local devices, answered = device_status()
    if not answered then
        state = unavailable()
        return
    end
    local saved, by_name, hotspot_active = read_saved()
    local networks = read_networks(by_name)
    state = {
        available = true,
        connection = read_connection(networks, devices),
        networks = networks,
        saved = saved,
        hotspot_active = hotspot_active,
        can_configure_ipv4 = can_configure_ipv4(),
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
        can_configure_ipv4 = state.can_configure_ipv4,
    }
end

local function finish(result)
    local message = result.stderr
    if not result.success then
        log_warn("nmcli failed: " .. message)
    end
    refresh()
    return { ok = result.success, error = message }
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
    if not subscription then subscribe() end
    local scan_only = pending_ms == NOISE_DELAY_MS and state.available
    -- Cleared before the read suspends, so a signal that arrives during it
    -- schedules another one.
    if pending_ms ~= nil then
        pending_ms = nil
        mesh.service.set_poll_interval(IDLE_POLL_MS)
    end
    if scan_only then refresh_scan() else refresh() end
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

function on_command_connect(self)
    local payload = mesh.service.payload()
    local ssid = payload.ssid
    if not safe_arg(ssid) then return { ok = false, error = "invalid network name" } end
    ssid = escaped_address[ssid] or ssid
    local password = tostring(payload.password or "")
    if password ~= "" then
        if not valid_secret(password) then return { ok = false, error = "invalid password" } end
        local plain = password:sub(1, 1) ~= "-" and { "device", "wifi", "connect", ssid, "password", password } or nil
        return finish(nmcli_with_secret({ "--ask", "device", "wifi", "connect", ssid }, password .. "\n", plain))
    end
    return finish(activate({ "device", "wifi", "connect", ssid }))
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
    return finish(activate({ "connection", "up", "id", name }))
end

function on_command_connection_down(self)
    local name = mesh.service.payload().name
    if not safe_arg(name) then return { ok = false, error = "invalid name" } end
    return finish(nmcli({ "connection", "down", "id", name }))
end

function on_command_set_hotspot(self)
    local payload = mesh.service.payload()
    if payload.enabled ~= true then
        local down = nmcli({ "connection", "down", "id", HOTSPOT })
        if not down.success then down = nmcli({ "connection", "down", "id", PLAIN_HOTSPOT }) end
        return finish(down)
    end
    local ssid, password = payload.ssid, tostring(payload.password or "")
    if not safe_arg(ssid) or #password < 8 or #password > 63 or password:find("[^ -~]") then
        return { ok = false, error = "a name and a password of 8 to 63 ASCII characters are required" }
    end
    local wifi = nil
    for _, d in ipairs(device_status()) do
        if d.kind == "wifi" then wifi = d.device; break end
    end
    if not safe_arg(wifi) then return { ok = false, error = "no Wi-Fi device" } end
    local up = { "connection", "up", "id", HOTSPOT, "passwd-file", "/dev/stdin" }
    if not mesh.service.can_exec("nmcli", up, { stdin = true }) then
        local plain = password:sub(1, 1) ~= "-" and { "device", "wifi", "hotspot", "ifname", wifi, "ssid", ssid, "password", password } or nil
        return finish(nmcli_with_secret(up, "", plain))
    end
    nmcli({ "connection", "delete", "id", HOTSPOT })
    -- `psk-flags 2` keeps the passphrase out of the saved profile.
    local added = nmcli({
        "connection", "add", "type", "wifi", "ifname", wifi, "con-name", HOTSPOT, "autoconnect", "no", "ssid", ssid,
        "802-11-wireless.mode", "ap", "ipv4.method", "shared", "ipv6.method", "disabled",
        "802-11-wireless-security.key-mgmt", "wpa-psk", "802-11-wireless-security.proto", "rsn",
        "802-11-wireless-security.pairwise", "ccmp", "802-11-wireless-security.group", "ccmp",
        "802-11-wireless-security.psk-flags", "2",
    })
    if not added.success then return finish(added) end
    -- The file format unescapes backslashes and trims spaces.
    local escaped = password:gsub("[^%w]", function(c) return string.format("\\%03o", c:byte()) end)
    return finish(nmcli_with_secret(up, HOTSPOT_SECRET .. ":" .. escaped .. "\n"))
end

-- Bluetooth through bluetoothctl.
--
-- Discovery runs as a bounded stream so a scan never blocks commands. BlueZ
-- signals mark the state dirty and the next poll re-reads it over D-Bus.
-- Without the `dbus.read` grants every refresh spawns one bluetoothctl per
-- device. An idle adapter is only re-read on the slow safety poll and after
-- commands.

state = {
    available = false,
    powered = false,
    scanning = false,
    adapter_name = "",
    can_rename_device = false,
    adapter_address = "",
    discoverable = false,
    pairable = false,
    paired_devices = {},
    nearby_devices = {},
}

local IDLE_POLL_MS = 60000
local DIRTY_POLL_MS = 2000
local UNMONITORED_POLL_MS = 4000
-- Pairing waits for the user and connecting pages a device that may be
-- asleep; BlueZ gives up on either within a minute.
local REMOTE = { timeout_ms = 70000 }
local SCAN_SECONDS = "12"
local MAX_NEARBY = 25
local ADAPTER = "org.bluez.Adapter1"
local DEVICE = "org.bluez.Device1"
local BATTERY = "org.bluez.Battery1"
local scan_stream = nil
local monitor = nil
local dirty = false

local function log_warn(message)
    mesh.log.warn("[bluetoothctl-bluetooth] " .. message)
end

local function valid_id(id)
    return type(id) == "string" and id:match("^%x%x:%x%x:%x%x:%x%x:%x%x:%x%x$") ~= nil
end

local function parse_devices(output)
    local list = {}
    for id, name in (output or ""):gmatch("Device (%x%x:%x%x:%x%x:%x%x:%x%x:%x%x) ([^\n]*)") do
        list[#list + 1] = { id = id, name = name }
    end
    return list
end

local function describe(device)
    local info = mesh.exec("bluetoothctl", { "info", device.id })
    local text = info.success and (info.stdout or "") or ""
    local icon = text:match("Icon: ([%w%-]+)") or ""
    local modalias = text:match("Modalias: ([^\n]+)") or ""
    return {
        id = device.id,
        address = device.id,
        name = text:match("\n%s*Alias: ([^\n]+)") or (device.name ~= "" and device.name or device.id),
        kind = icon,
        icon = icon,
        paired = text:match("Paired: (%a+)") == "yes",
        connected = text:match("Connected: (%a+)") == "yes",
        trusted = text:match("Trusted: (%a+)") == "yes",
        blocked = text:match("Blocked: (%a+)") == "yes",
        battery = tonumber(text:match("Battery Percentage: 0x%x+ %((%d+)%)")) or -1,
        rssi = tonumber(text:match("RSSI: [^%(]*%((%-?%d+)%)")) or 0,
        vendor_id = modalias:match("v(%x%x%x%x)") or "",
        product_id = modalias:match("p(%x%x%x%x)") or "",
    }
end

local function unavailable()
    return {
        available = false, powered = false, scanning = scan_stream ~= nil,
        adapter_name = "", adapter_address = "", discoverable = false, pairable = false, can_rename_device = false,
        paired_devices = {}, nearby_devices = {},
    }
end

local function bus_call(path, interface, member, signature, args)
    return mesh.dbus_call("system", {
        destination = "org.bluez", path = path, interface = interface, member = member,
        signature = signature, args = args,
    })
end

local function properties(path, interface)
    local reply = bus_call(path, "org.freedesktop.DBus.Properties", "GetAll", "s", { interface })
    if not reply.success then return nil end
    local values = {}
    for key, entry in reply.body[1].value do values[key] = entry.value end
    return values
end

-- Paths of the objects directly below `path`. One call for the whole tree,
-- ObjectManager.GetManagedObjects, can exceed the host's reply limit when many
-- devices are in range.
local function children(path, prefix)
    local reply = bus_call(path, "org.freedesktop.DBus.Introspectable", "Introspect")
    if not reply.success then return nil, reply.error end
    local paths = {}
    for name in reply.body[1].value:gmatch('<node name="([^"]+)"') do
        if name:sub(1, #prefix) == prefix then paths[#paths + 1] = path .. "/" .. name end
    end
    table.sort(paths)
    return paths
end

local function device_entry(path, device)
    local battery = device.Connected == true and properties(path, BATTERY) or {}
    local modalias = device.Modalias or ""
    return {
        id = device.Address,
        address = device.Address,
        name = device.Alias or device.Address,
        kind = device.Icon or "",
        icon = device.Icon or "",
        paired = device.Paired == true,
        connected = device.Connected == true,
        trusted = device.Trusted == true,
        blocked = device.Blocked == true,
        battery = battery.Percentage or -1,
        rssi = device.RSSI or 0,
        vendor_id = modalias:match("v(%x%x%x%x)") or "",
        product_id = modalias:match("p(%x%x%x%x)") or "",
    }
end

local function alias_args(path, name)
    return { "--system", "--", "set-property", "org.bluez", path, DEVICE, "Alias", "s", name }
end

local function can_rename_device()
    return mesh.service.has_capability("dbus.read:system:org.bluez:" .. ADAPTER)
        and mesh.service.has_capability("dbus.read:system:org.bluez:" .. DEVICE)
        and mesh.service.can_exec("busctl", alias_args("/org/bluez/hci0/dev_00_00_00_00_00_00", "probe"))
end

local function read_bus()
    local adapters, problem = children("/org/bluez", "hci")
    if not adapters then
        log_warn("reading BlueZ failed: " .. tostring(problem))
        return unavailable()
    end
    local adapter = adapters[1] and properties(adapters[1], ADAPTER)
    if not adapter then return unavailable() end
    local paired, nearby = {}, {}
    if adapter.Powered == true then
        for _, path in children(adapters[1], "dev_") or {} do
            -- A device can disappear between the listing and this read.
            local device = properties(path, DEVICE)
            if device and device.Address then
                if device.Paired == true then
                    paired[#paired + 1] = device_entry(path, device)
                elseif #nearby < MAX_NEARBY and device.Alias ~= device.Address:gsub(":", "-") then
                    nearby[#nearby + 1] = device_entry(path, device)
                end
            end
        end
    end
    return {
        available = true,
        can_rename_device = can_rename_device(),
        powered = adapter.Powered == true,
        scanning = scan_stream ~= nil,
        adapter_name = adapter.Alias or adapter.Name or "",
        adapter_address = adapter.Address or "",
        discoverable = adapter.Discoverable == true,
        pairable = adapter.Pairable == true,
        paired_devices = paired,
        nearby_devices = nearby,
    }
end

local function can_read_bus()
    for _, interface in { ADAPTER, DEVICE, BATTERY } do
        if not mesh.service.has_capability("dbus.read:system:org.bluez:" .. interface) then return false end
    end
    return true
end

local function refresh()
    if can_read_bus() then
        state = read_bus()
        return
    end
    local show = mesh.exec("bluetoothctl", { "show" })
    if not show.success or not (show.stdout or ""):find("Controller", 1, true) then
        state = unavailable()
        return
    end
    local text = show.stdout or ""
    local powered = text:match("Powered: (%a+)") == "yes"
    local paired, nearby = {}, {}
    if powered then
        local paired_ids = {}
        for _, device in ipairs(parse_devices(mesh.exec("bluetoothctl", { "devices", "Paired" }).stdout)) do
            paired_ids[device.id] = true
            paired[#paired + 1] = describe(device)
        end
        for _, device in ipairs(parse_devices(mesh.exec("bluetoothctl", { "devices" }).stdout)) do
            if #nearby < MAX_NEARBY and not paired_ids[device.id] and device.name ~= device.id:gsub(":", "-") then
                local entry = describe(device)
                entry.paired = false
                nearby[#nearby + 1] = entry
            end
        end
    end
    state = {
        available = true,
        can_rename_device = can_rename_device(),
        powered = powered,
        scanning = scan_stream ~= nil,
        adapter_name = text:match("Alias: ([^\n]*)") or text:match("Name: ([^\n]*)") or "",
        adapter_address = text:match("Controller (%x%x:%x%x:%x%x:%x%x:%x%x:%x%x)") or "",
        discoverable = text:match("Discoverable: (%a+)") == "yes",
        pairable = text:match("Pairable: (%a+)") == "yes",
        paired_devices = paired,
        nearby_devices = nearby,
    }
end

local function subscribe()
    -- ObjectManager announces devices from the root path, so the namespace
    -- cannot be narrowed to /org/bluez.
    monitor = mesh.dbus_subscribe("system", { sender = "org.bluez", path_namespace = "/" }) or nil
    mesh.service.set_poll_interval(monitor and IDLE_POLL_MS or UNMONITORED_POLL_MS)
end

function start(self)
    if not mesh.service.has_consumers() then return end
    subscribe()
    refresh()
end

function on_demand(self, active)
    if active then
        if not monitor then subscribe() end
        return
    end
    if monitor then mesh.close_stream(monitor) end
    monitor = nil
    dirty = false
end

function on_poll(self)
    if not monitor then subscribe() end
    -- Cleared before the read suspends, so a signal that arrives during it
    -- schedules another one.
    if dirty then
        dirty = false
        mesh.service.set_poll_interval(IDLE_POLL_MS)
    end
    refresh()
end

function on_stream_line(self, program, _line, id)
    if monitor == nil or id ~= monitor.id or dirty then
        return
    end
    dirty = true
    mesh.service.set_poll_interval(DIRTY_POLL_MS)
end

function on_stream_closed(self, program, _success, id)
    if monitor ~= nil and id == monitor.id then
        monitor = nil
        dirty = false
        mesh.service.set_poll_interval(UNMONITORED_POLL_MS)
    elseif program == "bluetoothctl" then
        scan_stream = nil
        refresh()
    end
end

local function run(args, options)
    local result = mesh.exec("bluetoothctl", args, options)
    if not result.success then
        log_warn("bluetoothctl " .. tostring(args[1]) .. " failed: " .. (result.stderr or result.stdout or "unknown error"))
    end
    refresh()
    return { ok = result.success, error = result.stderr }
end

function on_command_set_enabled(self)
    local enabled = mesh.service.payload().enabled == true
    return run({ "power", enabled and "on" or "off" })
end

function on_command_scan(self)
    if scan_stream ~= nil or not state.powered then
        return { ok = scan_stream ~= nil }
    end
    scan_stream = mesh.exec_stream("bluetoothctl", { "--timeout", SCAN_SECONDS, "scan", "on" }) or nil
    refresh()
    if not scan_stream then return { ok = false, error = "bluetoothctl could not start scanning" } end
    return { ok = true }
end

function on_command_pair(self)
    local id = mesh.service.payload().id
    if not valid_id(id) then return { ok = false, error = "invalid device id" } end
    local paired = mesh.exec("bluetoothctl", { "pair", id }, REMOTE)
    if paired.success then
        mesh.exec("bluetoothctl", { "trust", id })
        mesh.exec("bluetoothctl", { "connect", id }, REMOTE)
    else
        log_warn("pairing failed: " .. (paired.stderr or paired.stdout or "unknown error"))
    end
    refresh()
    return { ok = paired.success, error = paired.stderr }
end

function on_command_connect(self)
    local id = mesh.service.payload().id
    if not valid_id(id) then return { ok = false, error = "invalid device id" } end
    return run({ "connect", id }, REMOTE)
end

function on_command_disconnect(self)
    local id = mesh.service.payload().id
    if not valid_id(id) then return { ok = false, error = "invalid device id" } end
    return run({ "disconnect", id })
end

function on_command_forget(self)
    local id = mesh.service.payload().id
    if not valid_id(id) then return { ok = false, error = "invalid device id" } end
    return run({ "remove", id })
end

function on_command_set_trusted(self)
    local payload = mesh.service.payload()
    if not valid_id(payload.id) then return { ok = false, error = "invalid device id" } end
    return run({ payload.enabled == true and "trust" or "untrust", payload.id })
end

function on_command_set_discoverable(self)
    return run({ "discoverable", mesh.service.payload().enabled == true and "on" or "off" })
end

function on_command_set_pairable(self)
    return run({ "pairable", mesh.service.payload().enabled == true and "on" or "off" })
end

local function paired_name(id)
    for _, device in ipairs(state.paired_devices) do
        if device.id == id then return device.name end
    end
    return nil
end

-- bluetoothctl set-alias acts on its default device. Resolve the adapter
-- again in case hci indices changed, and verify both ends before writing.
local function paired_path(id)
    if not valid_id(id) or not valid_id(state.adapter_address) or not paired_name(id) then return nil end
    for _, path in ipairs(children("/org/bluez", "hci") or {}) do
        local adapter = path:match("^/org/bluez/hci%d+$") and properties(path, ADAPTER)
        if adapter and adapter.Address == state.adapter_address and adapter.Powered then
            local device_path = path .. "/dev_" .. id:upper():gsub(":", "_")
            local device = properties(device_path, DEVICE)
            if device and device.Address == id and device.Adapter == path and device.Paired then
                return device_path
            end
        end
    end
    return nil
end

function on_command_set_device_name(self)
    local payload = mesh.service.payload()
    local name = payload.name
    if type(name) ~= "string" or #name > 248 or name:find("%c") then return { ok = false, error = "invalid_name" } end
    name = name:match("^%s*(.-)%s*$")
    if name == "" or (utf8.len(name) or 65) > 64 then return { ok = false, error = "invalid_name" } end
    if not state.can_rename_device then return { ok = false, error = "not_permitted" } end
    local path = paired_path(payload.id)
    if not path then return { ok = false, error = "device_unavailable" } end
    local result = mesh.exec("busctl", alias_args(path, name))
    refresh()
    if not result.success or paired_name(payload.id) ~= name then return { ok = false, error = "rename_failed" } end
    return { ok = true }
end

function on_command_set_adapter_name(self)
    local name = tostring(mesh.service.payload().name or "")
    if name == "" or #name > 64 or name:sub(1, 1) == "-" then return { ok = false, error = "invalid name" } end
    return run({ "system-alias", name })
end

-- Presentation model for `mesh.bluetooth`. It is evaluated once per consuming
-- component, with that component's interface declaration and grants, so it
-- holds no state of its own: every function reads the service when called.
-- A view makes a reader reactive by assigning it to a global:
--     adapter = computed(bluetooth.status)
local model = {}

local found, bluetooth = pcall(require, "mesh.bluetooth@>=1.0")
if not found then
    bluetooth = nil
end

local function ready()
    return bluetooth ~= nil and bluetooth.available == true
end

local function string_or_empty(value)
    return type(value) == "string" and value or ""
end

local function finite_int(value)
    local number = tonumber(value)
    if number == nil or number ~= number or number == math.huge or number == -math.huge then
        return 0
    end
    return math.floor(number)
end

local function display_name(device)
    local name = string_or_empty(device.name)
    return name ~= "" and name or string_or_empty(device.address)
end

-- The adapter.
--   available        whether a Bluetooth service with an adapter is serving it
--   powered          whether the adapter is on
--   scanning         whether discovery is running
--   state            "unavailable", "off", "on" or "connected"
--   icon             semantic icon name
--   connected        how many paired devices are connected
--   device           name of the first connected device; "" when none is
--   can_rename_device  whether a paired device can be given a local alias
--   adapter_name     adapter alias; "" when unavailable
--   adapter_address  adapter hardware address; "" when unavailable
--   discoverable     whether other devices can find this adapter
--   pairable         whether the adapter accepts pairing requests
function model.status()
    if not ready() then
        return {
            available = false,
            powered = false,
            scanning = false,
            state = "unavailable",
            icon = "bluetooth",
            connected = 0,
            device = "",
            can_rename_device = false,
            adapter_name = "",
            adapter_address = "",
            discoverable = false,
            pairable = false,
        }
    end
    local powered = bluetooth.powered == true
    local connected, device = 0, ""
    if powered and type(bluetooth.paired_devices) == "table" then
        for _, paired in bluetooth.paired_devices do
            if paired.connected then
                connected += 1
                if connected == 1 then
                    device = display_name(paired)
                end
            end
        end
    end
    return {
        available = true,
        powered = powered,
        scanning = powered and bluetooth.scanning == true,
        state = not powered and "off" or connected > 0 and "connected" or "on",
        icon = "bluetooth",
        connected = connected,
        device = device,
        can_rename_device = bluetooth.can_rename_device == true,
        adapter_name = string_or_empty(bluetooth.adapter_name),
        adapter_address = string_or_empty(bluetooth.adapter_address),
        discoverable = bluetooth.discoverable == true,
        pairable = bluetooth.pairable == true,
    }
end

-- Paired devices, then nearby ones the adapter has discovered, each device
-- once; empty when the service is unavailable.
--   id          what device actions take
--   name        the device's name, or its address when it reports none
--   address     the device's hardware address; "" when unknown
--   kind        the provider's device class; "" when unknown
--   icon        the device's own icon name, or the Bluetooth glyph
--   paired      whether it is paired
--   connected   whether it is connected
--   trusted     whether the device is trusted
--   blocked     whether the device is blocked
--   state       "connected", "paired" or "nearby"
--   battery     whole charge, 1..100; 0 when the device reports none
--   rssi        signal strength in dBm; 0 when unknown
--   vendor_id   USB/Bluetooth vendor ID; "" when unknown
--   product_id  USB/Bluetooth product ID; "" when unknown
function model.devices()
    local list = {}
    if not ready() then
        return list
    end
    local seen = {}
    local groups = {
        type(bluetooth.paired_devices) == "table" and bluetooth.paired_devices or {},
        type(bluetooth.nearby_devices) == "table" and bluetooth.nearby_devices or {},
    }
    for _, group in groups do
        for _, device in group do
            if not seen[device.id] then
                seen[device.id] = true
                local connected = device.connected == true
                local paired = device.paired == true
                local icon = string_or_empty(device.icon)
                table.insert(list, {
                    id = device.id,
                    name = display_name(device),
                    address = string_or_empty(device.address),
                    kind = string_or_empty(device.kind),
                    icon = icon ~= "" and icon or "bluetooth",
                    paired = paired,
                    connected = connected,
                    trusted = device.trusted == true,
                    blocked = device.blocked == true,
                    state = connected and "connected" or paired and "paired" or "nearby",
                    battery = math.clamp(finite_int(device.battery), 0, 100),
                    rssi = finite_int(device.rssi),
                    vendor_id = string_or_empty(device.vendor_id),
                    product_id = string_or_empty(device.product_id),
                })
            end
        end
    end
    return list
end

-- Actions do nothing while the service is unavailable, and return whether
-- they reached it.

function model.set_enabled(enabled)
    if not ready() then
        return false
    end
    bluetooth.set_enabled(enabled == true)
    return true
end

function model.toggle()
    if not ready() then
        return false
    end
    bluetooth.set_enabled(not bluetooth.powered)
    return true
end

function model.scan()
    if not ready() then
        return false
    end
    bluetooth.scan()
    return true
end

-- Disconnect a connected paired device; connect any other.
function model.toggle_connection(id)
    if not ready() then
        return false
    end
    if type(bluetooth.paired_devices) == "table" then
        for _, device in bluetooth.paired_devices do
            if device.id == id and device.connected then
                bluetooth.disconnect(id)
                return true
            end
        end
    end
    bluetooth.connect(id)
    return true
end

function model.connect(id)
    if not ready() or type(id) ~= "string" or id == "" then
        return false
    end
    bluetooth.connect(id)
    return true
end

function model.disconnect(id)
    if not ready() or type(id) ~= "string" or id == "" then
        return false
    end
    bluetooth.disconnect(id)
    return true
end

function model.pair(id)
    if not ready() or type(id) ~= "string" or id == "" then
        return false
    end
    bluetooth.pair(id)
    return true
end

function model.forget(id)
    if not ready() or type(id) ~= "string" or id == "" then
        return false
    end
    bluetooth.forget(id)
    return true
end

function model.set_trusted(id, enabled)
    if not ready() or type(id) ~= "string" or id == "" then
        return false
    end
    bluetooth.set_trusted(id, enabled == true)
    return true
end

function model.set_device_name(id, name)
    if not ready() or not bluetooth.can_rename_device or type(id) ~= "string" or id == "" then return false end
    if type(name) ~= "string" or not name:find("%S") or name:find("%c") or (utf8.len(name) or 65) > 64 then return false end
    bluetooth.set_device_name(id, name)
    return true
end

function model.set_adapter_name(name)
    if not ready() or type(name) ~= "string" or name == "" then
        return false
    end
    bluetooth.set_adapter_name(name)
    return true
end

function model.set_discoverable(enabled)
    if not ready() then
        return false
    end
    bluetooth.set_discoverable(enabled == true)
    return true
end

function model.set_pairable(enabled)
    if not ready() then
        return false
    end
    bluetooth.set_pairable(enabled == true)
    return true
end

return model

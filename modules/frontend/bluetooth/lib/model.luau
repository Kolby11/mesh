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

local function display_name(device)
    return device.name ~= "" and device.name or device.address
end

-- The adapter.
--   available  whether a Bluetooth service with an adapter is serving it
--   powered    whether the adapter is on
--   scanning   whether discovery is running
--   state      "unavailable", "off", "on" or "connected"
--   icon       semantic icon name
--   connected  how many paired devices are connected
--   device     name of the first connected device; "" when none is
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
        }
    end
    local powered = bluetooth.powered == true
    local connected, device = 0, ""
    if powered then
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
    }
end

-- Paired devices, then nearby ones the adapter has discovered, each device
-- once; empty when the service is unavailable.
--   id         what `toggle_connection` takes
--   name       the device's name, or its address when it reports none
--   kind       the provider's device class; "" when unknown
--   icon       the device's own icon name, or the Bluetooth glyph
--   paired     whether it is paired
--   connected  whether it is connected
--   state      "connected", "paired" or "nearby"
--   battery    whole charge, 1..100; 0 when the device reports none
function model.devices()
    local list = {}
    if not ready() then
        return list
    end
    local seen = {}
    for _, group in { bluetooth.paired_devices, bluetooth.nearby_devices } do
        for _, device in group do
            if not seen[device.id] then
                seen[device.id] = true
                local connected = device.connected == true
                local paired = device.paired == true
                table.insert(list, {
                    id = device.id,
                    name = display_name(device),
                    kind = device.kind,
                    icon = device.icon ~= "" and device.icon or "bluetooth",
                    paired = paired,
                    connected = connected,
                    state = connected and "connected" or paired and "paired" or "nearby",
                    battery = math.clamp(math.floor(device.battery), 0, 100),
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
    for _, device in bluetooth.paired_devices do
        if device.id == id and device.connected then
            bluetooth.disconnect(id)
            return true
        end
    end
    bluetooth.connect(id)
    return true
end

return model

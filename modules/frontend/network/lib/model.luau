-- Presentation model for `mesh.network`. It is evaluated once per consuming
-- component, with that component's interface declaration and grants, so it
-- holds no state of its own: every function reads the service when called.
-- A view makes a reader reactive by assigning it to a global:
--     net = computed(network.status)
local model = {}

local found, network = pcall(require, "mesh.network@>=1.0")
if not found then
    network = nil
end

local function ready()
    return network ~= nil and network.available == true
end

-- A whole signal strength in 0..100, rounded to nearest; non-numbers, NaN
-- and infinities read as 0.
function model.strength(value)
    local number = tonumber(value)
    if number == nil or number ~= number or number == math.huge or number == -math.huge then
        return 0
    end
    return math.clamp(math.floor(number + 0.5), 0, 100)
end

-- The semantic icon for a Wi-Fi signal strength.
function model.icon(strength)
    local level = model.strength(strength)
    if level >= 66 then
        return "network-wireless-signal-excellent"
    elseif level >= 33 then
        return "network-wireless-signal-ok"
    end
    return "network-wireless-signal-weak"
end

-- The primary connection.
--   available     whether a network service is serving it
--   connected     whether the machine has a connection
--   kind          "wifi", "ethernet" or "none"; "none" when unavailable
--   state         "unavailable", "offline", "ethernet" or "wifi"
--   limited       connected without full connectivity (a captive portal,
--                 no route to the internet)
--   wifi_enabled  whether the Wi-Fi radio is on
--   ssid          the connected Wi-Fi network's name; "" off Wi-Fi and for
--                 a network that hides it
--   interface     device of the primary connection; "" when unknown
--   name          `ssid` on Wi-Fi, `interface` on a wire, "" otherwise
--   strength      whole Wi-Fi signal strength, 0..100; 0 off Wi-Fi
--   icon          semantic icon name
function model.status()
    if not ready() then
        return {
            available = false,
            connected = false,
            kind = "none",
            state = "unavailable",
            limited = false,
            wifi_enabled = false,
            ssid = "",
            interface = "",
            name = "",
            strength = 0,
            icon = "network-wireless-offline",
        }
    end
    local wifi_enabled = network.wifi_enabled == true
    local kind = type(network.kind) == "string" and network.kind or "none"
    if kind == "none" or kind == "" then
        return {
            available = true,
            connected = false,
            kind = "none",
            state = "offline",
            limited = false,
            wifi_enabled = wifi_enabled,
            ssid = "",
            interface = "",
            name = "",
            strength = 0,
            icon = "network-wireless-offline",
        }
    end
    local connectivity = type(network.connectivity) == "string" and network.connectivity or ""
    local limited = connectivity ~= "full" and connectivity ~= ""
    local interface = type(network.interface_name) == "string" and network.interface_name or ""
    if kind == "ethernet" then
        return {
            available = true,
            connected = true,
            kind = kind,
            state = "ethernet",
            limited = limited,
            wifi_enabled = wifi_enabled,
            ssid = "",
            interface = interface,
            name = interface,
            strength = 0,
            icon = "network-wired",
        }
    end
    local ssid = type(network.ssid) == "string" and network.ssid or ""
    local strength = model.strength(network.signal)
    return {
        available = true,
        connected = true,
        kind = kind,
        state = "wifi",
        limited = limited,
        wifi_enabled = wifi_enabled,
        ssid = ssid,
        interface = interface,
        name = ssid,
        strength = strength,
        icon = model.icon(strength),
    }
end

-- The Wi-Fi networks seen by the last scan, in the provider's order; empty
-- when the service is unavailable.
--   id         what `connect` takes
--   ssid       the network's name; "" for one that hides it
--   strength   whole signal strength, 0..100
--   secured    whether it asks for a key
--   connected  whether it is the connected network
--   icon       semantic icon name for its strength
function model.networks()
    local list = {}
    if not ready() or type(network.networks) ~= "table" then
        return list
    end
    for _, entry in network.networks do
        local strength = model.strength(entry.signal)
        table.insert(list, {
            id = entry.id,
            ssid = type(entry.ssid) == "string" and entry.ssid or "",
            strength = strength,
            secured = entry.secured == true,
            connected = entry.connected == true,
            icon = model.icon(strength),
        })
    end
    return list
end

-- Actions do nothing while the service is unavailable, and return whether
-- they reached it.

function model.set_wifi_enabled(enabled)
    if not ready() then
        return false
    end
    network.set_wifi_enabled(enabled == true)
    return true
end

-- Same as `set_wifi_enabled`, returning the underlying service call handle
-- (or nil when unavailable) for callers that await completion status.
function model.set_wifi_enabled_async(enabled)
    if not ready() then
        return nil
    end
    return network.set_wifi_enabled(enabled == true)
end

function model.toggle_wifi()
    if not ready() then
        return false
    end
    network.set_wifi_enabled(not network.wifi_enabled)
    return true
end

function model.scan()
    if not ready() then
        return false
    end
    network.scan()
    return true
end

-- Same as `scan`, returning the underlying service call handle (or nil when
-- unavailable) for callers that await completion status.
function model.scan_async()
    if not ready() then
        return nil
    end
    return network.scan()
end

function model.connect(id)
    if not ready() then
        return false
    end
    network.connect(id)
    return true
end

return model

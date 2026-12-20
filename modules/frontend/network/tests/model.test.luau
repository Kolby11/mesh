local test = require("mesh.test")
local real_require = require

local function load_with(service)
    require = function(name)
        if name == "mesh.network@>=1.0" then
            if service == nil then
                error("service unavailable")
            end
            return service
        end
        return real_require(name)
    end
    local ok, result = pcall(real_require, "@mesh/network/model")
    require = real_require
    assert(ok, result)
    return result
end

test("unavailable service returns safe defaults and rejects actions", function(h)
    local network = load_with({ available = false, wifi_enabled = true, kind = "wifi", ssid = "Orchard", signal = 80 })
    h.expect(network.status()).equals({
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
    })
    h.expect(network.networks()).equals({})
    h.expect(network.set_wifi_enabled(true)).equals(false)
    h.expect(network.set_wifi_enabled_async(true)).equals(nil)
    h.expect(network.toggle_wifi()).equals(false)
    h.expect(network.scan()).equals(false)
    h.expect(network.scan_async()).equals(nil)
    h.expect(network.connect("ap1")).equals(false)
end)

test("status reports offline, ethernet, wifi, and networks cleanly", function(h)
    local svc = {
        available = true,
        wifi_enabled = true,
        kind = "wifi",
        connectivity = "limited",
        ssid = "Orchard",
        interface_name = "wlan0",
        signal = 82,
        networks = {
            { id = "1", ssid = "Orchard", signal = 82, secured = true, connected = true },
            { id = "2", ssid = "Cafe", signal = 40, secured = false, connected = false },
        },
    }
    local network = load_with(svc)

    local wifi = network.status()
    h.expect(wifi.available).equals(true)
    h.expect(wifi.connected).equals(true)
    h.expect(wifi.state).equals("wifi")
    h.expect(wifi.limited).equals(true)
    h.expect(wifi.wifi_enabled).equals(true)
    h.expect(wifi.ssid).equals("Orchard")
    h.expect(wifi.name).equals("Orchard")
    h.expect(wifi.strength).equals(82)
    h.expect(wifi.icon).equals("network-wireless-signal-excellent")

    local list = network.networks()
    h.expect(list).count(2)
    h.expect(list[1].connected).equals(true)
    h.expect(list[2].icon).equals("network-wireless-signal-ok")

    svc.kind = "ethernet"
    svc.connectivity = "full"
    svc.interface_name = "eth0"
    local eth = network.status()
    h.expect(eth.state).equals("ethernet")
    h.expect(eth.limited).equals(false)
    h.expect(eth.name).equals("eth0")
    h.expect(eth.icon).equals("network-wired")

    svc.kind = "none"
    local offline = network.status()
    h.expect(offline.state).equals("offline")
    h.expect(offline.connected).equals(false)
end)

test("actions dispatch and async variants return call handles", function(h)
    local calls = {}
    local wifi_handle = { await = function() return { status = "ok" } end }
    local scan_handle = { await = function() return { status = "ok" } end }
    local svc = {
        available = true,
        wifi_enabled = false,
        set_wifi_enabled = function(enabled)
            calls[#calls + 1] = { "set_wifi_enabled", enabled }
            return wifi_handle
        end,
        scan = function()
            calls[#calls + 1] = { "scan" }
            return scan_handle
        end,
        connect = function(id)
            calls[#calls + 1] = { "connect", id }
        end,
    }
    local network = load_with(svc)

    h.expect(network.set_wifi_enabled(true)).equals(true)
    h.expect(network.set_wifi_enabled_async(false)).equals(wifi_handle)
    h.expect(network.toggle_wifi()).equals(true)
    h.expect(network.scan()).equals(true)
    h.expect(network.scan_async()).equals(scan_handle)
    h.expect(network.connect("ap-1")).equals(true)

    h.expect(calls).equals({
        { "set_wifi_enabled", true },
        { "set_wifi_enabled", false },
        { "set_wifi_enabled", true },
        { "scan" },
        { "scan" },
        { "connect", "ap-1" },
    })
end)

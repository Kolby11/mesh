local test = require("mesh.test")
local real_require = require

local function load_with(service)
    require = function(name)
        if name == "mesh.bluetooth@>=1.0" then
            if service == nil then
                error("service unavailable")
            end
            return service
        end
        return real_require(name)
    end
    local ok, result = pcall(real_require, "@mesh/bluetooth/model")
    require = real_require
    assert(ok, result)
    return result
end

test("unavailable service returns safe defaults and rejects actions", function(h)
    local bluetooth = load_with({ available = false, powered = true, adapter_name = "studio" })
    h.expect(bluetooth.status()).equals({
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
    })
    h.expect(bluetooth.devices()).equals({})
    h.expect(bluetooth.set_enabled(true)).equals(false)
    h.expect(bluetooth.toggle()).equals(false)
    h.expect(bluetooth.scan()).equals(false)
    h.expect(bluetooth.toggle_connection("AA")).equals(false)
    h.expect(bluetooth.connect("AA")).equals(false)
    h.expect(bluetooth.disconnect("AA")).equals(false)
    h.expect(bluetooth.pair("AA")).equals(false)
    h.expect(bluetooth.forget("AA")).equals(false)
    h.expect(bluetooth.set_trusted("AA", true)).equals(false)
    h.expect(bluetooth.set_device_name("AA", "Headphones")).equals(false)
    h.expect(bluetooth.set_adapter_name("desk")).equals(false)
    h.expect(bluetooth.set_discoverable(true)).equals(false)
    h.expect(bluetooth.set_pairable(true)).equals(false)
end)

test("status exposes adapter fields and devices include admin details", function(h)
    local bluetooth = load_with({
        available = true,
        powered = true,
        scanning = true,
        adapter_name = "studio",
        adapter_address = "00:11:22:33:44:55",
        discoverable = true,
        pairable = true,
        paired_devices = {
            {
                id = "AA",
                name = "Headphones",
                address = "AA:BB:CC:DD:EE:FF",
                kind = "audio",
                icon = "audio-headphones",
                paired = true,
                connected = true,
                trusted = true,
                blocked = false,
                battery = 74,
                rssi = -48,
                vendor_id = "054C",
                product_id = "0CE6",
            },
            {
                id = "BB",
                name = "",
                address = "11:22:33:44:55:66",
                kind = "keyboard",
                icon = "",
                paired = true,
                connected = false,
                battery = -1,
            },
        },
        nearby_devices = {
            { id = "AA", name = "Duplicate", address = "AA:BB:CC:DD:EE:FF", paired = false, connected = false, battery = -1 },
            { id = "CC", name = "Phone", address = "CC:DD:EE:FF:00:11", icon = "phone", paired = false, connected = false, battery = -1, rssi = -62 },
        },
    })

    local status = bluetooth.status()
    h.expect(status.available).equals(true)
    h.expect(status.powered).equals(true)
    h.expect(status.scanning).equals(true)
    h.expect(status.state).equals("connected")
    h.expect(status.connected).equals(1)
    h.expect(status.device).equals("Headphones")
    h.expect(status.adapter_name).equals("studio")
    h.expect(status.adapter_address).equals("00:11:22:33:44:55")
    h.expect(status.discoverable).equals(true)
    h.expect(status.pairable).equals(true)

    local devices = bluetooth.devices()
    h.expect(devices).count(3)
    h.expect(devices[1]).equals({
        id = "AA",
        name = "Headphones",
        address = "AA:BB:CC:DD:EE:FF",
        kind = "audio",
        icon = "audio-headphones",
        paired = true,
        connected = true,
        trusted = true,
        blocked = false,
        state = "connected",
        battery = 74,
        rssi = -48,
        vendor_id = "054C",
        product_id = "0CE6",
    })
    h.expect(devices[2].name).equals("11:22:33:44:55:66")
    h.expect(devices[2].icon).equals("bluetooth")
    h.expect(devices[2].battery).equals(0)
    h.expect(devices[2].state).equals("paired")
    h.expect(devices[3].state).equals("nearby")
    h.expect(devices[3].rssi).equals(-62)
end)

test("device and adapter actions validate arguments and dispatch", function(h)
    local calls = {}
    local svc = {
        available = true,
        powered = true,
        paired_devices = { { id = "AA", connected = true } },
        nearby_devices = {},
        set_enabled = function(enabled) calls[#calls + 1] = { "set_enabled", enabled } end,
        scan = function() calls[#calls + 1] = { "scan" } end,
        connect = function(id) calls[#calls + 1] = { "connect", id } end,
        disconnect = function(id) calls[#calls + 1] = { "disconnect", id } end,
        pair = function(id) calls[#calls + 1] = { "pair", id } end,
        forget = function(id) calls[#calls + 1] = { "forget", id } end,
        set_trusted = function(id, enabled) calls[#calls + 1] = { "set_trusted", id, enabled } end,
        can_rename_device = true,
        set_device_name = function(id, name) calls[#calls + 1] = { "set_device_name", id, name } end,
        set_adapter_name = function(name) calls[#calls + 1] = { "set_adapter_name", name } end,
        set_discoverable = function(enabled) calls[#calls + 1] = { "set_discoverable", enabled } end,
        set_pairable = function(enabled) calls[#calls + 1] = { "set_pairable", enabled } end,
    }
    local bluetooth = load_with(svc)

    h.expect(bluetooth.set_enabled(false)).equals(true)
    h.expect(bluetooth.toggle()).equals(true)
    h.expect(bluetooth.scan()).equals(true)
    h.expect(bluetooth.toggle_connection("AA")).equals(true)
    h.expect(bluetooth.toggle_connection("BB")).equals(true)
    h.expect(bluetooth.connect("BB")).equals(true)
    h.expect(bluetooth.connect("")).equals(false)
    h.expect(bluetooth.disconnect("AA")).equals(true)
    h.expect(bluetooth.pair("CC")).equals(true)
    h.expect(bluetooth.forget("AA")).equals(true)
    h.expect(bluetooth.set_trusted("AA", true)).equals(true)
    h.expect(bluetooth.status().can_rename_device).equals(true)
    h.expect(bluetooth.set_device_name("AA", "Studio")).equals(true)
    h.expect(bluetooth.set_device_name("AA", "  ")).equals(false)
    h.expect(bluetooth.set_adapter_name("workstation")).equals(true)
    h.expect(bluetooth.set_adapter_name("")).equals(false)
    h.expect(bluetooth.set_discoverable(true)).equals(true)
    h.expect(bluetooth.set_pairable(false)).equals(true)

    h.expect(calls).equals({
        { "set_enabled", false },
        { "set_enabled", false },
        { "scan" },
        { "disconnect", "AA" },
        { "connect", "BB" },
        { "connect", "BB" },
        { "disconnect", "AA" },
        { "pair", "CC" },
        { "forget", "AA" },
        { "set_trusted", "AA", true },
        { "set_device_name", "AA", "Studio" },
        { "set_adapter_name", "workstation" },
        { "set_discoverable", true },
        { "set_pairable", false },
    })
end)

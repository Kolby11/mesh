local test = require("mesh.test")

local uuid = "32dc39ca-26f0-4462-ad39-4db81714a652"
local service = "mesh.network-details"
local automatic = {
    revision = "r1", method = "auto", addresses = "", gateway = "",
    dns = "", ignore_auto_dns = false, metered = "unknown",
}
local manual = {
    revision = "r2", method = "manual", addresses = "192.0.2.10/24", gateway = "192.0.2.1",
    dns = "192.0.2.2,192.0.2.3", ignore_auto_dns = true, metered = "yes",
}

local function details(h, allowed)
    local ui = h.mount({
        width = 1200, output = { width = 1320, height = 900 },
        services = {
            ["mesh.network"] = { available = true, wifi_enabled = true },
            [service] = {
                available = true, can_configure_ipv4 = allowed, networks = {},
                connection = { kind = "none", name = "", ssid = "" },
                saved = { { name = "Orchard", kind = "wifi", uuid = uuid, active = false, autoconnect = true } },
            },
        },
    })
    h.advance(200)
    ui:find({ role = "tab", name = "Wi-Fi & Network" }):click()
    h.advance(300)
    ui:find({ role = "button", name = "Orchard" }):click()
    h.advance(200)
    return ui
end

local function edit(h, ui, profile)
    h.reply(service, "read_ipv4", { ok = true, profile = profile })
    ui:find({ role = "button", name = "Edit connection settings" }):click()
    h.advance(200)
end

local function calls(ui, method)
    local list = {}
    for _, call in ui:calls(service) do
        if call.method == method then list[#list + 1] = call.args end
    end
    return list
end

test("IPv4 controls explain missing grants and never issue a command", function(h)
    local ui = details(h, false)
    h.expect(ui:find({ role = "button", name = "Edit connection settings" }).disabled).equals(true)
    h.expect(ui:find({ role = "button", name = "Edit connection settings" }).attrs["aria-description"]).contains("@mesh/nmcli-network-details")
    h.expect(calls(ui, "read_ipv4")).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("IPv4 settings read on demand and submit manual DNS and metering together by UUID", function(h)
    local ui = details(h, true)
    h.expect(calls(ui, "read_ipv4")).count(0)
    edit(h, ui, automatic)
    h.expect(calls(ui, "read_ipv4")).equals({ { uuid = uuid } })
    h.expect(ui:find({ role = "radio", name = "Automatic (DHCP)" }).checked).equals(true)
    ui:find({ role = "radio", name = "Manual" }):click()
    h.advance(100)
    ui:find({ role = "text-input", name = "IPv4 addresses with prefix" }):type("192.0.2.10/24")
    ui:find({ role = "text-input", name = "IPv4 gateway" }):type("192.0.2.1")
    ui:find({ role = "text-input", name = "DNS servers" }):type("192.0.2.2, 192.0.2.3")
    ui:find({ role = "radio", name = "Metered" }):click()
    h.advance(100)
    h.reply(service, "set_ipv4", { ok = true, profile = manual })
    ui:find({ role = "button", name = "Save changes" }):click()
    h.advance(200)
    h.expect(calls(ui, "set_ipv4")).equals({ {
        uuid = uuid, revision = "r1", method = "manual", addresses = "192.0.2.10/24", gateway = "192.0.2.1",
        dns = "192.0.2.2, 192.0.2.3", ignore_auto_dns = false, metered = "yes",
    } })
    h.expect(calls(ui, "connection_up")).count(0)
    h.expect(ui:text()).contains("Saved. Reconnect")
    h.expect(ui:diagnostics()).count(0)
end)

test("IPv4 settings can clear static fields and preserve edits when a write fails", function(h)
    local ui = details(h, true)
    edit(h, ui, manual)
    h.expect(ui:find({ role = "radio", name = "Manual" }).checked).equals(true)
    h.expect(ui:find({ role = "radio", name = "Metered" }).checked).equals(true)
    ui:find({ role = "radio", name = "Automatic (DHCP)" }):click()
    h.advance(100)
    ui:find({ role = "radio", name = "Automatic DNS" }):click()
    ui:find({ role = "radio", name = "Detect automatically" }):click()
    h.advance(100)
    h.reply(service, "set_ipv4", { ok = false, error = "changed" })
    ui:find({ role = "button", name = "Save changes" }):click()
    h.advance(200)
    h.expect(calls(ui, "set_ipv4")).equals({ {
        uuid = uuid, revision = "r2", method = "auto", addresses = "", gateway = "", dns = "", ignore_auto_dns = false, metered = "unknown",
    } })
    h.expect(ui:text()).contains("The saved profile changed.")
    h.expect(ui:find({ role = "radio", name = "Detect automatically" }).checked).equals(true)
    h.reply(service, "read_ipv4", { ok = true, profile = manual })
    ui:find({ role = "button", name = "Reload profile" }):click()
    h.advance(200)
    h.expect(ui:find({ role = "radio", name = "Metered" }).checked).equals(true)
    ui:find({ role = "button", name = "Cancel" }):click()
    h.advance(100)
    h.expect(ui:query({ role = "radio", name = "Manual" })).equals(nil)
    h.expect(calls(ui, "set_ipv4")).count(1)
    h.expect(ui:diagnostics()).count(0)
end)

test("IPv4 custom DNS keeps DHCP and offers a correction for invalid addresses", function(h)
    local ui = details(h, true)
    edit(h, ui, automatic)
    ui:find({ role = "radio", name = "Custom only" }):click()
    h.advance(100)
    ui:find({ role = "button", name = "Save changes" }):click()
    h.advance(100)
    h.expect(calls(ui, "set_ipv4")).count(0)
    h.expect(ui:text()).contains("Enter valid, distinct")
    ui:find({ role = "text-input", name = "DNS servers" }):type("192.0.2.500")
    h.reply(service, "set_ipv4", { ok = false, error = "invalid_dns" })
    ui:find({ role = "button", name = "Save changes" }):click()
    h.advance(200)
    h.expect(calls(ui, "set_ipv4")[1].ignore_auto_dns).equals(true)
    h.expect(calls(ui, "set_ipv4")[1].method).equals("auto")
    h.expect(ui:text()).contains("Enter valid, distinct")
    h.expect(ui:diagnostics()).count(0)
end)

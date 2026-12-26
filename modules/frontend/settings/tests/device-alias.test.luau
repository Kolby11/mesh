local test = require("mesh.test")

local function device(h, allowed)
    local service = {
        available = true, powered = true, adapter_name = "Notebook", can_rename_device = allowed,
        paired_devices = {
            { id = "AA", name = "Headphones", icon = "audio-headphones", paired = true, connected = true, battery = 74, address = "AA" },
            { id = "BB", name = "Studio", icon = "audio-headphones", paired = true, connected = false, battery = -1, address = "BB" },
        },
        nearby_devices = {},
    }
    local ui = h.mount({ services = { ["mesh.bluetooth"] = service }, width = 1200, output = { width = 1320, height = 900 } })
    h.advance(200)
    ui:find({ role = "tab", name = "Bluetooth" }):click()
    h.advance(200)
    ui:find({ role = "button", name = "Studio" }):click()
    h.advance(200)
    return ui
end

test("Bluetooth device alias targets a disconnected paired device and supports Enter", function(h)
    local ui = device(h, true)
    h.expect(ui:find({ role = "button", name = "Rename device" }).disabled).equals(true)
    h.reply("mesh.bluetooth", "set_device_name", { ok = true })
    local field = ui:find({ role = "text-input", name = "Device name" })
    field:type("  Desk audio  ")
    h.advance(100)
    h.expect(ui:find({ role = "button", name = "Rename device" }).disabled).equals(false)
    field:focus()
    ui:press("Enter")
    h.advance(200)
    local sent = ui:calls("mesh.bluetooth")
    h.expect(#sent).equals(1)
    h.expect(sent[1].method).equals("set_device_name")
    h.expect(sent[1].args).equals({ id = "BB", name = "Desk audio" })
    h.expect(ui:text()).contains("Renamed to “Desk audio”.")
    h.expect(ui:diagnostics()).count(0)
end)

test("Bluetooth device alias keeps failed edits available until cancelled", function(h)
    local ui = device(h, true)
    h.reply("mesh.bluetooth", "set_device_name", { ok = false, error = "rename_failed" })
    ui:find({ role = "text-input", name = "Device name" }):type("Office")
    h.advance(100)
    ui:find({ role = "button", name = "Rename device" }):click()
    h.advance(200)
    h.expect(ui:text()).contains("Could not rename this device.")
    h.expect(ui:find({ role = "button", name = "Rename device" }).disabled).equals(false)
    ui:find({ role = "button", name = "Cancel" }):click()
    h.advance(100)
    h.expect(ui:find({ role = "button", name = "Rename device" }).disabled).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

test("Bluetooth device alias without permission explains how to enable it", function(h)
    local ui = device(h, false)
    h.expect(ui:query({ role = "text-input", name = "Device name" })).equals(nil)
    h.expect(ui:text()).contains("@mesh/bluetoothctl-bluetooth")
    h.expect(ui:calls("mesh.bluetooth")).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

local test = require("mesh.test")

local function about(h, can_rename, sk)
    local ui = h.mount({
        width = sk and 620 or 1200, output = { width = 1320, height = 900 },
        settings = sk and { shell = { i18n = { locale = "sk" } } } or nil,
        services = { ["mesh.device"] = {
            available = true, hostname = "desktop", can_rename = can_rename,
            os_name = "NixOS", os_version = "26", kernel = "linux",
            architecture = "x86_64", desktop = "test", uptime_seconds = 3600,
        } },
    })
    h.advance(200)
    ui:find({ role = "tab", name = sk and "O systéme" or "About" }):click()
    h.advance(300)
    return ui
end

test("computer name edits check the hostname that was opened", function(h)
    local ui = about(h, true)
    ui:find({ role = "button", name = "Rename this computer" }):press("Enter")
    h.advance(150)
    local field = ui:find({ role = "text-input", name = "New computer name" })
    h.expect(field.focused).equals(true)
    field:type("desk-42")
    h.advance(100)
    h.reply("mesh.device", "set_hostname", { ok = true })
    ui:find({ role = "button", name = "Apply name" }):click()
    h.advance(300)
    local calls = ui:calls("mesh.device")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_hostname")
    h.expect(calls[1].args).equals({ name = "desk-42", expected = "desktop" })
    h.expect(ui:text()).contains("This computer is now named “desk-42”.")
    h.expect(ui:calls("mesh.bluetooth")).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("computer name rejects invalid input and reports a denied change", function(h)
    local ui = about(h, true)
    ui:find({ role = "button", name = "Rename this computer" }):click()
    h.advance(100)
    ui:find({ role = "text-input", name = "New computer name" }):type("--invalid")
    h.expect(ui:find({ role = "button", name = "Apply name" }).disabled).equals(true)
    ui:find({ role = "button", name = "Cancel" }):click()
    h.advance(100)
    h.expect(ui:calls("mesh.device")).count(0)
    ui:find({ role = "button", name = "Rename this computer" }):click()
    h.advance(100)
    ui:find({ role = "text-input", name = "New computer name" }):type("laptop")
    h.reply("mesh.device", "set_hostname", { ok = false, error = "rename_failed" })
    ui:find({ role = "button", name = "Apply name" }):click()
    h.advance(300)
    h.expect(table.concat(ui:text(), "|"):find("networking.hostName", 1, true) ~= nil).truthy()
    h.expect(ui:find({ role = "text-input", name = "New computer name" }).value).equals("laptop")
end)

test("computer name remains readable without the system permission", function(h)
    local ui = about(h, false, true)
    h.expect(ui:text()).contains("desktop")
    h.expect(ui:find({ role = "button", name = "Premenovať tento počítač" }).disabled).equals(true)
    h.expect(table.concat(ui:text(), "|"):find("networking.hostName", 1, true) ~= nil).truthy()
    h.expect(ui:calls("mesh.device")).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

local test = require("mesh.test")
local provider = "@mesh/wpctl-audio-devices"

local function open(h, devices, sk)
    local ui = h.mount({
        width = sk and 620 or 1200, output = { width = 1320, height = 900 },
        settings = sk and { shell = { i18n = { locale = "sk" } } } or nil,
        services = { ["mesh.audio-devices"] = devices },
    })
    h.advance(200)
    ui:find({ role = "tab", name = sk and "Súkromie a bezpečnosť" or "Privacy & Security" }):click()
    h.advance(300)
    return ui
end

test("input activity shows current connections and hides only the indicators", function(h)
    local ui = open(h, { available = true, privacy_indicators = true, microphone_active = true, camera_active = false })
    local control = ui:find({ role = "switch", name = "Camera and microphone indicators" })
    h.expect(control.checked).equals(true)
    h.expect(ui:text()).contains("In use")
    h.expect(ui:text()).contains("No active connection")
    control:click()
    h.advance(150)
    local calls = ui:calls("mesh.settings")
    h.expect(calls[#calls].method).equals("set_provider_setting")
    h.expect(calls[#calls].args).equals({ module_id = provider, field = "privacy_indicators", value = false })
    h.expect(ui:calls("mesh.audio-devices")).count(0)
    h.service("mesh.audio-devices", { available = false })
    h.advance(150)
    h.expect(ui:find({ role = "switch", name = "Camera and microphone indicators" }).disabled).truthy()
    h.expect(ui:text()).contains("Unknown")
    h.expect(ui:diagnostics()).count(0)
end)

test("input activity never reports an unobserved microphone or camera as idle", function(h)
    local ui = open(h, { available = true }, true)
    local control = ui:find({ role = "switch", name = "Indikátory kamery a mikrofónu" })
    h.expect(control.disabled).truthy()
    h.expect(control.rect.x + control.rect.width <= 621).truthy()
    h.expect(ui:text()).contains("Neznáme")
    h.expect(ui:diagnostics()).count(0)
end)

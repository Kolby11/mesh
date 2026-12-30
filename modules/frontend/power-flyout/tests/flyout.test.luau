local test = require("mesh.test")

local function services()
    return {
        ["mesh.power"] = {
            available = true, level = 64, charging = false, time_remaining_minutes = 95,
            energy_now_watt_hours = 32, energy_full_watt_hours = 50,
        },
        ["mesh.power-profile"] = { available = true, profile = "balanced", profiles = { "power-saver", "balanced" } },
        ["mesh.brightness"] = { available = true, level = 40 },
    }
end

-- The flyout anchors to its host's `power` button, so alone it stays closed.
local function mount(h, options)
    options = options or {}
    options.services = options.services or services()
    return h.mount(options)
end

local function contents(ui)
    local found = {}
    for _, node in ui:all({ tag = "text", hidden = true }) do found[#found + 1] = node.attrs.content end
    return found
end

local function mode(ui, label)
    for _, node in ui:all({ class = "mode", hidden = true }) do
        if node.name == label then return node end
    end
    error("no mode named " .. label)
end

test("the flyout shows battery details and the backlight level", function(h)
    local ui = mount(h)
    h.expect(contents(ui)).contains("64%").contains("Discharging").contains("1:35").contains("32.0 / 50.0 Wh")
    local slider = ui:find({ class = "backlight", hidden = true })
    h.expect(tonumber(slider.value)).equals(40)
    h.expect(slider.attrs["aria-label"]).equals("Brightness")
    h.expect(ui:diagnostics()).count(0)
end)

test("the profile buttons mark the current mode and set another", function(h)
    local ui = mount(h)
    h.expect(mode(ui, "Balanced").pressed).equals(true)
    h.expect(mode(ui, "Saver").pressed).equals(false)
    h.expect(mode(ui, "Performance").disabled).equals(true)
    mode(ui, "Saver"):click()
    local calls = ui:calls("mesh.power-profile")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_profile")
    h.expect(calls[1].args.profile).equals("power-saver")
    h.expect(calls[1].status).equals("completed")
end)

test("a desktop on mains hides the battery rows, and Slovak names the controls", function(h)
    local ui = mount(h, {
        services = { ["mesh.power"] = { available = true, level = 0, charging = false } },
        settings = { shell = { i18n = { locale = "sk" } } },
    })
    h.expect(contents(ui)).contains("Sieťové napájanie").contains("Úsporný").lacks("Zostáva")
    h.expect(ui:all({ class = "detail", hidden = true })).count(0)
    h.expect(ui:find({ class = "backlight", hidden = true }).disabled).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

test("without a power service the battery row claims neither mains nor a charge", function(h)
    local ui = mount(h, { services = {} })
    local summary = ui:find({ class = "summary", hidden = true })
    h.expect(summary.text).lacks("AC power")
    h.expect(contents(ui)).contains("—")
    h.expect(contents(ui)).lacks("AC power")
    h.service("mesh.power", { available = true, level = 0, charging = false })
    h.advance(50)
    h.expect(contents(ui)).contains("AC power")
end)

test("the backlight slider dims without a backlight", function(h)
    local ui = mount(h, { services = {} })
    local idle = ui:find({ class = "backlight", hidden = true })
    h.expect(idle.disabled).truthy()
    h.service("mesh.brightness", { available = true, level = 40 })
    h.advance(50)
    local live = ui:find({ class = "backlight", hidden = true })
    h.expect(live.disabled).falsy()
    h.expect(idle.opacity).below(live.opacity)
end)

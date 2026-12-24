local test = require("mesh.test")

local function services()
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 0 } },
        },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.session"] = {},
    }
end

local function mount(h, options)
    options = options or {}
    options.services = options.services or services()
    options.width = 1920
    local ui = h.mount(options)
    h.advance(600)
    return ui
end

local function tags(ui)
    local list = {}
    for _, tag in ui:all({ class = "shelf-tag" }) do
        list[#list + 1] = tag.attrs["aria-label"]
    end
    return list
end

test("the bins follow the window manager and focus on click", function(h)
    local ui = mount(h)
    local bins = ui:all({ class = "shelf-bin" })
    h.expect(bins).count(6)
    h.expect(bins[2].pressed).truthy()
    h.expect(bins[1].classes).contains("shelf-bin-busy")
    h.service("mesh.wm", { active_workspace = 1 })
    bins = ui:all({ class = "shelf-bin" })
    h.expect(bins[1].pressed).truthy()
    h.expect(bins[2].pressed).falsy()
    bins[4]:click()
    local calls = ui:calls("mesh.wm")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("focus_workspace")
    h.expect(calls[1].args.id).equals(4)
    h.expect(ui:diagnostics()).count(0)
end)

test("the bins prop sets the shortest run", function(h)
    local ui = h.mount({ services = services(), props = { bins = 3 } })
    h.expect(ui:all({ class = "shelf-bin" })).count(3)
end)

test("the tags name the battery, network and volume", function(h)
    local ui = mount(h)
    h.expect(tags(ui)).equals({ "Battery 64%", "Attic · 55%", "Volume 40%" })
    h.expect(ui:text()).contains("64%").contains("40%")
    h.service("mesh.power", { charging = true, level = 70 })
    h.service("mesh.network", { kind = "ethernet" })
    h.service("mesh.audio", { muted = true })
    h.expect(tags(ui)).equals({ "Charging, 70%", "Wired connection", "muted" })
    h.service("mesh.power", { charging = false, level = 0, energy_full_watt_hours = 0 })
    h.service("mesh.network", { kind = "none" })
    h.service("mesh.audio", { available = false })
    h.expect(tags(ui)).equals({ "On mains power", "Offline", "Audio unavailable" })
    h.expect(ui:text()).contains("AC").contains("—")
end)

test("the breaker asks before it acts", function(h)
    local ui = mount(h)
    ui:find({ ref = "shelfBreaker" }):tap()
    ui:find({ role = "button", name = "Restart" }):click()
    h.expect(ui:text()).contains("Restart now?")
    ui:find({ role = "button", name = "Cancel" }):click()
    h.expect(ui:text()).lacks("Restart now?")
    ui:find({ role = "button", name = "Shut down" }):click()
    h.expect(ui:calls("mesh.session")).count(0)
    ui:find({ role = "button", name = "Do it" }):click()
    h.expect(ui:calls("mesh.session")).count(1)
    h.expect(ui:calls("mesh.session")[1].method).equals("poweroff")
end)

test("a reopened breaker starts from the choices again", function(h)
    local ui = mount(h)
    ui:find({ ref = "shelfBreaker" }):tap()
    ui:find({ role = "button", name = "Restart" }):click()
    ui:find({ ref = "shelfBreaker" }):tap()
    h.advance(1000)
    ui:find({ ref = "shelfBreaker" }):tap()
    h.expect(ui:text()).lacks("Restart now?").contains("Sleep")
end)

test("the breaker is dead without a session service", function(h)
    local ui = mount(h)
    h.service("mesh.session", { available = false })
    ui:find({ ref = "shelfBreaker" }):tap()
    h.expect(ui:find({ role = "button", name = "Shut down" }).disabled).truthy()
end)

test("the shelf reads in Slovak", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(tags(ui)[1]).differs("Battery 64%").contains("64")
    ui:find({ ref = "shelfBreaker" }):tap()
    h.expect(ui:text()).lacks("BREAKER").lacks("Restart")
    h.expect(ui:diagnostics()).count(0)
end)

local test = require("mesh.test")

local function services()
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 0 } },
        },
        ["mesh.system"] = { cpu = 25, memory_used = 8, memory_total = 16 },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.notifications"] = { notifications = {} },
        ["mesh.apps"] = { installed = {
            { id = "files", name = "Files", icon = "", pinned = false, running = true, focused = false, windows = 1 },
            { id = "firefox", name = "Firefox", icon = "", pinned = false, running = false, focused = false, windows = 0 },
            { id = "terminal", name = "Terminal", icon = "", pinned = false, running = false, focused = false, windows = 0 },
        } },
        ["mesh.session"] = {},
    }
end

local function mount(h, settings)
    local ui = h.mount({ services = services(), settings = settings })
    h.advance(1000)
    return ui
end

local function dial_labels(ui)
    local list = {}
    for _, node in ui:all({ class = "pr-dial-block" }) do
        local label = node.attrs["aria-label"]
        if label then list[#list + 1] = label end
    end
    return list
end

test("the channel keys follow the window manager and focus on click", function(h)
    local ui = mount(h)
    local keys = ui:all({ class = "pr-channel" })
    h.expect(keys).count(5)
    h.expect(keys[1].attrs["aria-label"]).equals("Workspace 1")
    h.expect(keys[2].pressed).truthy()
    h.service("mesh.wm", { active_workspace = 1 })
    keys = ui:all({ class = "pr-channel" })
    h.expect(keys[1].pressed).truthy()
    h.expect(keys[2].pressed).falsy()
    keys[4]:click()
    local calls = ui:calls("mesh.wm")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("focus_workspace")
    h.expect(calls[1].args.id).equals(4)
    h.expect(ui:diagnostics()).count(0)
end)

test("the load dial follows the processor and memory", function(h)
    local ui = mount(h)
    h.expect(dial_labels(ui)).contains("Processor 25%, memory 50%")
    h.expect(ui:text()).contains("25").contains("M50")
    h.service("mesh.system", { cpu = 90 })
    h.expect(dial_labels(ui)).contains("Processor 90%, memory 50%")
    h.expect(ui:all({ class = "pr-arc-hot", hidden = true })).count(1)
end)

test("a lost load reading empties the dial", function(h)
    local ui = mount(h)
    h.service("mesh.system", { cpu = 90 })
    h.service("mesh.system", { available = false })
    h.expect(dial_labels(ui)).contains("System load unavailable")
    h.expect(ui:text()).contains("NO DATA").lacks("90")
    h.expect(ui:all({ class = "pr-arc-hot", hidden = true })).count(0)
end)

test("the volume dial reports level, mute and a missing service", function(h)
    local ui = mount(h)
    local function label()
        return ui:find({ ref = "phosphorVolume" }).attrs["aria-label"]
    end
    h.expect(label()).equals("Volume 40%, open the fader")
    h.service("mesh.audio", { muted = true, percent = 55 })
    h.expect(label()).equals("Volume 55%, open the fader")
    h.expect(ui:text()).contains("MUTED")
    h.service("mesh.audio", { available = false })
    h.expect(label()).equals("Audio unavailable")
end)

test("the battery dial reports charge, charging and mains power", function(h)
    local ui = mount(h)
    h.expect(dial_labels(ui)).contains("Battery 64%")
    h.service("mesh.power", { charging = true, level = 70 })
    h.expect(dial_labels(ui)).contains("Charging, 70%")
    h.expect(ui:text()).contains("CHG")
    h.service("mesh.power", { charging = false, level = 0, energy_full_watt_hours = 0 })
    h.expect(dial_labels(ui)).contains("Mains power")
    h.expect(ui:text()).contains("MAINS")
end)

test("the network meter follows the connection", function(h)
    local ui = mount(h)
    local function label()
        return ui:find({ class = "pr-net" }).attrs["aria-label"]
    end
    h.expect(label()).equals("Wi-Fi Attic, 55%")
    h.expect(ui:text()).contains("55%")
    h.service("mesh.network", { kind = "ethernet" })
    h.expect(label()).equals("Wired connection")
    h.service("mesh.network", { kind = "none" })
    h.expect(label()).equals("Offline")
end)

test("the launcher lists, filters and starts applications", function(h)
    local ui = mount(h)
    ui:find({ ref = "phosphorLaunch" }):tap()
    h.expect(ui:text()).contains("3 CH")
    h.expect(ui:all({ class = "pp-row" })).count(3)
    ui:find({ ref = "phosphorQuery" }):type("fi")
    h.expect(ui:all({ class = "pp-row" })).count(2)
    h.expect(ui:text()).contains("2 CH").lacks("Terminal")
    ui:find({ ref = "phosphorQuery" }):type("zz")
    h.expect(ui:text()).contains("No applications match")
end)

test("Enter starts the first match", function(h)
    local ui = mount(h)
    ui:find({ ref = "phosphorLaunch" }):tap()
    ui:find({ ref = "phosphorQuery" }):type("fire")
    ui:find({ ref = "phosphorQuery" }):press("Enter")
    local calls = ui:calls("mesh.apps")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("activate")
    h.expect(calls[1].args.id).equals("firefox")
end)

test("a click starts the application and the list follows new installs", function(h)
    local ui = mount(h)
    ui:find({ ref = "phosphorLaunch" }):tap()
    h.service("mesh.apps", { installed = {
        { id = "gimp", name = "GIMP", icon = "", pinned = false, running = false, focused = false, windows = 0 },
    } })
    h.expect(ui:all({ class = "pp-row" })).count(1)
    ui:find({ class = "pp-row" }):click()
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("gimp")
end)

test("the signals panel lists, dismisses and clears notifications", function(h)
    local ui = mount(h)
    h.expect(ui:find({ ref = "phosphorSignal" }).attrs["aria-label"]).equals("Notifications")
    h.service("mesh.notifications", { notifications = {
        { id = 7, app_name = "Mail", summary = "Lunch", body = "At noon" },
        { id = 8, app_name = "Chat", summary = "Hello", body = "" },
    } })
    h.expect(ui:find({ ref = "phosphorSignal" }).attrs["aria-label"]).equals("2 notifications")
    ui:find({ ref = "phosphorSignal" }):tap()
    h.expect(ui:text()).contains("MAIL").contains("Lunch").contains("At noon")
    ui:all({ class = "pp-x" })[1]:click()
    local chips = ui:all({ class = "pp-chip" })
    chips[1]:click()
    chips[2]:click()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("dismiss")
    h.expect(calls[1].args.id).equals(7)
    h.expect(calls[2].method).equals("set_dnd")
    h.expect(calls[3].method).equals("clear")
    h.service("mesh.notifications", { notifications = {} })
    h.expect(ui:text()).contains("No signals received")
end)

test("the power panel calls the session and says when it is offline", function(h)
    local ui = mount(h)
    ui:find({ ref = "phosphorPower" }):tap()
    h.expect(ui:text()).lacks("SESSION SERVICE OFFLINE")
    h.service("mesh.session", { available = false })
    h.expect(ui:text()).contains("SESSION SERVICE OFFLINE")
    h.expect(ui:all({ class = "pp-power-key" })[2].disabled).truthy()
    h.service("mesh.session", { available = true })
    ui:all({ class = "pp-power-key" })[2]:click()
    local calls = ui:calls("mesh.session")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("reboot")
end)

test("the lab key shows and hides the instrument lab", function(h)
    local ui = mount(h)
    ui:find({ role = "button", name = "Instrument lab" }):click()
    h.expect(ui:surface_requests("show")[1].surface).equals("@mesh/phosphor-workspace")
    ui:find({ role = "button", name = "Instrument lab" }):click()
    h.expect(ui:surface_requests("hide")[1].surface).equals("@mesh/phosphor-workspace")
end)

test("the rail reads in Slovak", function(h)
    local ui = mount(h, { shell = { i18n = { locale = "sk" } } })
    h.expect(ui:all({ class = "pr-channel" })[1].attrs["aria-label"]).differs("Workspace 1").contains("1")
    h.expect(ui:find({ ref = "phosphorVolume" }).attrs["aria-label"]).differs("Volume 40%, open the fader").contains("40")
    ui:find({ ref = "phosphorPower" }):tap()
    h.expect(ui:text()).lacks("POWER").lacks("SLEEP")
    h.expect(ui:diagnostics()).count(0)
end)

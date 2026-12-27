local test = require("mesh.test")

local function app(id, name, state)
    local entry = { id = id, name = name, icon = "", pinned = false, running = false, focused = false, windows = 0 }
    for key, value in state or {} do
        entry[key] = value
    end
    return entry
end

local function services()
    return {
        ["mesh.apps"] = {
            apps = {
                app("files", "Files", { pinned = true }),
                app("terminal", "Terminal", { running = true, focused = true, windows = 1 }),
            },
            installed = {
                app("files", "Files", { pinned = true }),
                app("firefox", "Firefox"),
                app("terminal", "Terminal", { running = true }),
            },
        },
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 0 } },
        },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.notifications"] = { notifications = {} },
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

local function tray(ui)
    local list = {}
    for _, node in ui:all({ class = "fr-tray-item" }) do
        list[#list + 1] = node.attrs["aria-label"]
    end
    return list
end

test("the taskbar shows applications and starts the one clicked", function(h)
    local ui = mount(h)
    h.expect(ui:query({ role = "button", name = "Switch to Terminal" })).exists()
    ui:all({ class = "fr-task" })[1]:click()
    local calls = ui:calls("mesh.apps")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("activate")
    h.expect(calls[1].args.id).equals("files")
    h.service("mesh.apps", { apps = { app("gimp", "GIMP", { running = true }) } })
    h.expect(ui:query({ role = "button", name = "Switch to GIMP" })).exists()
    h.expect(ui:query({ role = "button", name = "Switch to Terminal" })).missing()
    h.expect(ui:diagnostics()).count(0)
end)

test("the workspace keys follow the window manager and focus on click", function(h)
    local ui = mount(h)
    local desks = ui:all({ class = "fr-desk" })
    h.expect(desks).count(4)
    h.expect(desks[2].pressed).truthy()
    h.service("mesh.wm", { active_workspace = 6 })
    desks = ui:all({ class = "fr-desk" })
    h.expect(desks).count(6)
    h.expect(desks[6].pressed).truthy()
    desks[1]:click()
    local calls = ui:calls("mesh.wm")
    h.expect(calls[1].method).equals("focus_workspace")
    h.expect(calls[1].args.id).equals(1)
end)

test("the tray names the network, volume and battery", function(h)
    local ui = mount(h)
    h.expect(tray(ui)).equals({ "Attic, signal 55%", "Volume 40%", "Battery 64%" })
    h.service("mesh.network", { kind = "ethernet" })
    h.service("mesh.audio", { muted = true })
    h.service("mesh.power", { charging = true, level = 70 })
    h.expect(tray(ui)).equals({ "Wired network", "Muted", "Battery 70%, charging" })
    h.service("mesh.network", { kind = "none" })
    h.service("mesh.audio", { available = false })
    h.service("mesh.power", { charging = false, level = 0, energy_full_watt_hours = 0 })
    h.expect(tray(ui)).equals({ "Not connected", "No sound device" })
end)

test("the volume item mutes and the bell opens notifications without clearing them", function(h)
    local ui = mount(h)
    ui:all({ class = "fr-tray-item" })[2]:click()
    h.expect(ui:calls("mesh.audio")[1].method).contains("mute")
    h.service("mesh.notifications", { notifications = {
        { id = 1, app_name = "Mail", summary = "One", body = "" },
        { id = 2, app_name = "Mail", summary = "Two", body = "" },
    } })
    h.expect(tray(ui)[1]).equals("View notifications (2)")
    ui:find({ ref = "frNotices" }):press("Enter")
    h.advance(300)
    h.expect(ui:calls("mesh.notifications")).count(0)
    h.expect(ui:text()).contains("One").contains("Two")
    ui:find({ role = "button", name = "Clear all" }):click()
    h.expect(ui:calls("mesh.notifications")[1].method).equals("clear")
    h.service("mesh.notifications", { notifications = {} })
    h.advance(300)
    h.expect(ui:text()).contains("No notifications")
    ui:press("Escape")
    h.advance(300)
    h.expect(ui:query({ ref = "frNotices" })).missing()
    h.expect(ui:diagnostics()).count(0)
end)

test("scrolling up over the volume item raises it and scrolling down lowers it", function(h)
    local ui = mount(h)
    ui:all({ class = "fr-tray-item" })[2]:wheel(1)
    ui:all({ class = "fr-tray-item" })[2]:wheel(-1)
    h.expect(ui:calls("mesh.audio")[1].method).equals("volume_up")
    h.expect(ui:calls("mesh.audio")[2].method).equals("volume_down")
end)

test("the start menu lists applications and starts one", function(h)
    local ui = mount(h)
    ui:find({ ref = "frStart" }):tap()
    h.expect(ui:text()).contains("Firefox").contains("Settings")
    ui:find({ role = "button", name = "All Programs" }):click()
    ui:find({ class = "fr-row", name = "Firefox" }):click()
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("firefox")
end)

test("typing in the start menu filters and Enter starts the first match", function(h)
    local ui = mount(h)
    ui:find({ ref = "frStart" }):tap()
    ui:find({ role = "text-input" }):type("fire")
    h.expect(ui:all({ class = "fr-row", name = "Firefox" })).count(1)
    ui:find({ role = "text-input" }):press("Enter")
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("firefox")
end)

test("the start menu locks, and turns off only after asking", function(h)
    local ui = mount(h)
    ui:find({ ref = "frStart" }):tap()
    ui:find({ role = "button", name = "Lock" }):click()
    h.expect(ui:calls("mesh.session-lock")[1].method).equals("lock")
    ui:find({ ref = "frStart" }):tap()
    ui:find({ role = "button", name = "Shut down" }):click()
    h.expect(ui:calls("mesh.session")).count(0)
    ui:find({ role = "button", name = "Restart" }):click()
    h.expect(ui:calls("mesh.session")[1].method).equals("reboot")
end)

test("the power choices are disabled without a session service", function(h)
    local state = services()
    state["mesh.session"] = { available = false }
    local ui = mount(h, { services = state })
    ui:find({ ref = "frStart" }):tap()
    ui:find({ role = "button", name = "Shut down" }):click()
    h.expect(ui:find({ role = "button", name = "Restart" }).disabled).truthy()
    h.expect(ui:text()).contains("Power control is not available")
end)

test("the taskbar reads in Slovak", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(tray(ui)[2]).differs("Volume 40%").contains("40")
    ui:find({ ref = "frStart" }):tap()
    h.expect(ui:text()).lacks("Settings").lacks("All Programs")
    h.expect(ui:diagnostics()).count(0)
end)

test("the desktop shows pinned applications and the settings shortcut", function(h)
    local ui = mount(h, { props = { view = "desktop" } })
    ui:find({ role = "button", name = "Files" }):click()
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("files")
    h.expect(ui:query({ role = "button", name = "Terminal" })).missing()
    h.service("mesh.apps", { apps = { app("gimp", "GIMP", { pinned = true }) } })
    h.expect(ui:query({ role = "button", name = "GIMP" })).exists()
    h.expect(ui:query({ role = "button", name = "Settings" })).exists()
    h.expect(ui:diagnostics()).count(0)
end)

test("the clock opens a calendar that steps through the months", function(h)
    local ui = mount(h)
    ui:find({ ref = "frClock" }):tap()
    h.advance(300)
    h.expect(ui:all({ class = "fr-cal-today" })).count(1)
    h.expect(ui:find({ class = "fr-cal-time" })).exists()
    local title = ui:find({ class = "fr-cal-title" }).text
    ui:find({ role = "button", name = "Next month" }):click()
    h.expect(ui:find({ class = "fr-cal-title" }).text == title).falsy()
    ui:find({ role = "button", name = "Previous month" }):click()
    h.expect(ui:find({ class = "fr-cal-title" }).text).equals(title)
    h.expect(ui:diagnostics()).count(0)
end)

test("calendar keyboard paging and reopening always offer a route back to today", function(h)
    local ui = mount(h)
    local function open()
        ui:find({ ref = "frClock" }):press("Enter")
        h.advance(300)
    end
    local function month() return ui:find({ class = "fr-cal-title" }).text end
    open()
    local current = month()
    ui:press("PageUp")
    h.expect(month()).differs(current)
    ui:press("PageDown")
    h.expect(month()).equals(current)
    ui:press("PageDown")
    h.expect(month()).differs(current)
    ui:press("Home")
    h.expect(month()).equals(current)
    ui:press("PageUp")
    ui:press("Escape")
    h.advance(300)
    h.expect(ui:find({ ref = "frClock" }).focused).truthy()
    open()
    h.expect(month()).equals(current)
    h.expect(ui:diagnostics()).count(0)
end)

test("the calendar reads the first weekday from the shell locale", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { first_day = "saturday" } } } })
    ui:find({ ref = "frClock" }):tap()
    h.advance(300)
    local names = ui:all({ class = "fr-cal-name", hidden = true })
    h.expect(names[1].attrs.content).equals("Sat")
    h.expect(names[2].attrs.content).equals("Sun")
    h.expect(ui:diagnostics()).count(0)
end)

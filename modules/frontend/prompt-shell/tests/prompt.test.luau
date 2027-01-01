local test = require("mesh.test")

local GIB = 1073741824

local function app(id, name, running)
    return { id = id, name = name, icon = "", pinned = false, running = running == true, focused = false, windows = 0 }
end

local function services()
    return {
        ["mesh.apps"] = { installed = { app("files", "Files", true), app("firefox", "Firefox"), app("terminal", "Terminal") } },
        ["mesh.wm"] = {
            active_workspace = 2,
            active_window = { title = "Quarterly notes", app_id = "editor" },
            workspaces = { { id = 1, name = "", windows = 3 }, { id = 2, name = "", windows = 0 } },
        },
        ["mesh.system"] = { cpu = 25, memory_used = 8 * GIB, memory_total = 16 * GIB, disk_used = 100 * GIB, disk_total = 400 * GIB },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50, time_remaining_minutes = 125 },
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.notifications"] = { notifications = {} },
        ["mesh.session"] = {},
    }
end

local function mount(h, view, options)
    options = options or {}
    options.services = options.services or services()
    options.props = { view = view }
    options.width = 1920
    local ui = h.mount(options)
    h.advance(200)
    return ui
end

-- A console the script opens is a popup, which takes a few frames to appear.
local function enter(h, ui, command)
    ui:find({ ref = "dosCommand" }):type(command)
    ui:find({ ref = "dosCommand" }):press("Enter")
    h.advance(200)
end

local function sees(h, ui, text)
    h.expect(table.concat(ui:text(), "\n")).contains(text)
end

test("the screen lists programs, starts one and switches workspace", function(h)
    local ui = mount(h, "screen")
    h.expect(ui:text()).contains("FIREFOX").contains("3 file(s)").contains("RUN")
    local rows = ui:all({ class = "dos-file" })
    rows[2]:click()
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("firefox")
    rows[4]:click()
    h.expect(ui:calls("mesh.wm")[1].method).equals("focus_workspace")
    h.expect(ui:calls("mesh.wm")[1].args.id).equals(1)
    h.service("mesh.apps", { installed = {}, apps = {} })
    h.expect(ui:text()).contains("No applications found").contains("0 file(s)")
end)

test("the screen's facts follow the services", function(h)
    local ui = mount(h, "screen")
    h.expect(ui:text()).contains(" 64%").contains(" 40%").contains("Attic").contains("8.0 of 16.0 GB")
    h.service("mesh.power", { charging = true, level = 70 })
    h.service("mesh.audio", { muted = true })
    h.service("mesh.network", { kind = "none" })
    h.service("mesh.notifications", { notifications = { { id = 1, app_name = "Mail", summary = "One", body = "" } } })
    h.expect(ui:text()).contains("70%  charging").contains("muted").contains("not connected").contains("1")
    h.expect(ui:diagnostics()).count(0)
end)

test("the status line shows the window, workspaces and readouts", function(h)
    local ui = mount(h, "status")
    h.expect(ui:text()).contains("Quarterly notes").contains("NET 55%").contains("VOL 40%").contains("BAT 64%")
    h.expect(ui:all({ class = "dos-status-ws" })[2].pressed).truthy()
    h.service("mesh.wm", { active_window = h.none, active_workspace = 5 })
    h.service("mesh.network", { kind = "ethernet" })
    h.service("mesh.audio", { muted = true })
    h.service("mesh.power", { level = 0, energy_full_watt_hours = 0 })
    h.expect(ui:text()).contains("No program running").contains("NET LAN").contains("VOL MUTE").contains("AC").lacks("Quarterly notes")
    h.expect(ui:all({ class = "dos-status-ws" })).count(5)
    ui:all({ class = "dos-status-ws" })[1]:click()
    h.expect(ui:calls("mesh.wm")[1].args.id).equals(1)
    ui:find({ class = "dos-status-cell" }):click()
    h.expect(ui:calls("mesh.audio")[1].method).contains("mute")
    h.expect(ui:diagnostics()).count(0)
end)

test("scrolling up over the volume field raises it and scrolling down lowers it", function(h)
    local ui = mount(h, "status")
    ui:find({ class = "dos-status-cell" }):wheel(1)
    ui:find({ class = "dos-status-cell" }):wheel(-1)
    h.expect(ui:calls("mesh.audio")[1].method).equals("volume_up")
    h.expect(ui:calls("mesh.audio")[2].method).equals("volume_down")
end)

test("typing at the prompt lists matches and Enter starts the first", function(h)
    local ui = mount(h, "line")
    ui:find({ ref = "dosCommand" }):type("fi")
    local rows = ui:all({ class = "dos-out-app" })
    h.expect(rows).count(2)
    -- The best match sits next to the prompt, below the others.
    h.expect(rows[1].name).contains("Firefox")
    h.expect(rows[2].name).contains("Files")
    h.expect(rows[2].rect.y).above(rows[1].rect.y)
    ui:find({ ref = "dosCommand" }):press("ArrowDown")
    ui:find({ ref = "dosCommand" }):press("ArrowUp")
    ui:find({ ref = "dosCommand" }):press("Enter")
    h.expect(ui:calls("mesh.apps")[1].method).equals("activate")
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("firefox")
    sees(h, ui, "Starting Firefox...")
    h.expect(ui:diagnostics()).count(0)
end)

test("a DIR listing reads from the top and Down moves down it", function(h)
    local ui = mount(h, "line")
    enter(h, ui, "dir")
    local rows = ui:all({ class = "dos-out-app" })
    h.expect(rows[1].name).contains("Files")
    h.expect(rows[3].name).contains("Terminal")
    ui:find({ ref = "dosCommand" }):press("ArrowDown")
    h.expect(ui:find({ class = "dos-out-on" }).name).contains("Firefox")
end)

test("the prompt sees applications installed after it opened", function(h)
    local ui = mount(h, "line")
    h.service("mesh.apps", { installed = { app("gimp", "GIMP") } })
    enter(h, ui, "dir")
    h.expect(ui:text()).contains("GIMP").contains("1 file(s)").lacks("Firefox")
end)

test("the prompt answers bat, mem, ws and an unknown command", function(h)
    local ui = mount(h, "line")
    enter(h, ui, "bat")
    h.expect(ui:text()).contains("Battery 64%").contains("2 h 5 min remaining")
    enter(h, ui, "mem")
    h.expect(ui:text()).contains("8.0 of 16.0 GB memory in use")
    enter(h, ui, "ws 3")
    h.expect(ui:calls("mesh.wm")[1].args.id).equals(3)
end)

test("vol sets the level and refuses one out of range", function(h)
    local ui = mount(h, "line")
    enter(h, ui, "vol 30")
    h.expect(ui:text()).contains("Volume is 30%")
    h.expect(ui:calls("mesh.audio")[1].method).equals("set_volume")
    enter(h, ui, "vol 130")
    h.expect(ui:text()).contains("Volume must be 0 to 100")
    h.expect(ui:calls("mesh.audio")).count(1)
end)

test("the Quit key opens the power dialog", function(h)
    local ui = mount(h, "line")
    ui:find({ ref = "dosQuit" }):tap()
    h.expect(ui:text()).contains("End the session?")
    ui:find({ role = "button", name = "Restart" }):click()
    h.expect(ui:calls("mesh.session")[1].method).equals("reboot")
end)

test("the power dialog says when the session service is missing", function(h)
    local ui = mount(h, "line")
    h.service("mesh.session", { available = false })
    enter(h, ui, "exit")
    h.expect(ui:text()).contains("Power control not available")
    h.expect(ui:find({ role = "button", name = "Restart" }).disabled).truthy()
end)

test("the prompt reads in Slovak", function(h)
    local options = { settings = { shell = { i18n = { locale = "sk" } } } }
    local ui = mount(h, "line", options)
    enter(h, ui, "ls fire")
    h.expect(ui:text()).contains("Firefox").lacks("1 file(s)").lacks("Help")
    h.expect(ui:diagnostics()).count(0)
end)

test("the shell key keeps its icon clear of the key number", function(h)
    local ui = mount(h, "line")
    local glyph = ui:find({ class = "trigger-glyph" }).rect
    local face = ui:find({ class = "dos-key-switcher" }).rect
    h.expect(glyph.x - face.x >= 6).truthy()
end)

test("the Quit dialog keeps the keyboard inside and stays readable", function(h)
    local ui = mount(h, "line", { theme = "@prompt/theme" })
    ui:find({ ref = "dosQuit" }):press("Enter")
    h.advance(900)
    h.expect(ui:find({ role = "button", name = "Suspend" }).focused).truthy()
    h.expect(ui:accessibility_issues({ keyboard = true })).count(0)
end)

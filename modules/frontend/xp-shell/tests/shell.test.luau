local test = require("mesh.test")

local function app(id, name, state)
    local entry = { id = id, name = name, icon = "", pinned = false, running = false, focused = false, windows = 0 }
    for key, value in state or {} do entry[key] = value end
    return entry
end

local function window(id, title, class, state)
    local entry = { id = id, title = title, app = class, workspace = 1, focus_order = 0, focused = false, minimized = false }
    for key, value in state or {} do entry[key] = value end
    return entry
end

local function services()
    return {
        ["mesh.apps"] = {
            apps = {
                app("org.gnome.Nautilus", "Files", { pinned = true }),
                app("kitty", "Kitty", { running = true, windows = 2 }),
            },
            installed = {
                app("org.gnome.Nautilus", "Files", { pinned = true }),
                app("firefox", "Firefox"),
                app("kitty", "Kitty", { running = true }),
            },
        },
        ["mesh.wm"] = {
            active_workspace = 1,
            workspaces = { { id = 1, name = "1", windows = 2 } },
            windows = {
                window("0x2", "Notes", "kitty", { focused = true }),
                window("0x1", "Build", "kitty", { focus_order = 1 }),
            },
        },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.notifications"] = { notifications = {} },
        ["mesh.session"] = {},
    }
end

local function mount(h, view, options)
    options = options or {}
    options.services = options.services or services()
    options.props = { view = view }
    options.width = options.width or 1920
    local ui = h.mount(options)
    h.advance(600)
    return ui
end

local function task_names(ui)
    local list = {}
    for _, node in ui:all({ class = "xp-task" }) do list[#list + 1] = node.attrs["aria-label"] end
    return list
end

test("each open window has a button that keeps its place when focus moves", function(h)
    local ui = mount(h, "taskbar")
    h.expect(task_names(ui)).equals({ "Switch to Build", "Notes, current window" })
    h.service("mesh.wm", { windows = {
        window("0x1", "Build", "kitty", { focused = true }),
        window("0x2", "Notes", "kitty", { focus_order = 1 }),
        window("0x3", "Mail", "firefox", { focus_order = 2, minimized = true }),
    } })
    h.expect(task_names(ui)).equals({ "Build, current window", "Switch to Notes", "Restore Mail" })
    h.expect(ui:diagnostics()).count(0)
end)

test("the tray updates its privacy indicator without moving focus or covering tasks", function(h)
    local mocks = services()
    mocks["mesh.audio-devices"] = { available = true, privacy_indicators = true, microphone_active = true }
    local ui = mount(h, "taskbar", { services = mocks })
    local indicator = { class = "capture-status" }
    h.expect(ui:find(indicator).name).equals("Microphone in use")
    ui:find({ ref = "xpStart" }):focus()
    h.service("mesh.audio-devices", { camera_active = true })
    h.expect(ui:find(indicator).name).equals("Microphone and camera in use")
    h.expect(ui:find({ ref = "xpStart" }).focused).truthy()
    h.expect(task_names(ui)).equals({ "Switch to Build", "Notes, current window" })
    h.service("mesh.audio-devices", { privacy_indicators = false })
    h.expect(ui:all(indicator)).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("a window button focuses, and minimizes the window that has focus", function(h)
    local ui = mount(h, "taskbar")
    local buttons = ui:all({ class = "xp-task" })
    buttons[1]:click()
    buttons[2]:click()
    local calls = ui:calls("mesh.wm")
    h.expect(calls[1].method).equals("focus_window")
    h.expect(calls[1].args.id).equals("0x1")
    h.expect(calls[2].method).equals("minimize_window")
    h.expect(calls[2].args.id).equals("0x2")
end)

test("running applications stand in when the compositor lists no windows", function(h)
    local mocks = services()
    mocks["mesh.wm"].windows = nil
    local ui = mount(h, "taskbar", { services = mocks })
    h.expect(task_names(ui)).equals({ "Switch to Kitty" })
    ui:all({ class = "xp-task" })[1]:click()
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("kitty")
end)

test("show desktop puts windows away and brings them back", function(h)
    local ui = mount(h, "taskbar")
    local button = ui:find({ role = "button", name = "Show desktop" })
    button:click()
    h.expect(ui:calls("mesh.wm")).count(2)
    h.service("mesh.wm", { windows = {
        window("0x2", "Notes", "kitty", { minimized = true }),
        window("0x1", "Build", "kitty", { minimized = true }),
    } })
    ui:find({ role = "button", name = "Show desktop" }):click()
    local calls = ui:calls("mesh.wm")
    h.expect(calls).count(4)
    h.expect(calls[4].method).equals("focus_window")
end)

test("the start menu lists programs, searches and starts one", function(h)
    local ui = mount(h, "taskbar")
    ui:find({ ref = "xpStart" }):tap()
    h.advance(100)
    h.expect(ui:text()).contains("Control Panel").contains("Firefox").contains("My Computer").contains("Turn Off Computer")
    ui:find({ role = "button", name = "All Programs" }):click()
    h.advance(100)
    h.expect(ui:query({ role = "button", name = "Back" })).exists()
    ui:find({ ref = "menuSearch" }):type("fire")
    h.advance(100)
    ui:all({ class = "xp-row" })[1]:click()
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("firefox")
    h.expect(ui:popups()[1].closing).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("the volume popup sets the level and the calendar steps months", function(h)
    local ui = mount(h, "taskbar")
    ui:find({ ref = "xpVolume" }):tap()
    h.advance(100)
    h.expect(ui:query({ role = "slider", name = "Volume" })).exists()
    ui:find({ role = "checkbox", name = "Mute" }):tap()
    h.advance(50)
    h.expect(ui:calls("mesh.audio")[1].method).contains("mute")
    ui:find({ ref = "xpClock" }):tap()
    h.advance(100)
    h.expect(ui:all({ class = "xp-cal-today" })).count(1)
    ui:find({ role = "button", name = "Next month" }):click()
    ui:find({ role = "button", name = "Next month" }):click()
    h.expect(ui:query({ class = "xp-cal-today" })).missing()
    h.expect(ui:diagnostics()).count(0)
end)

test("the turn off dialog runs a session action and waits for the service", function(h)
    local ui = mount(h, "turnoff")
    ui:find({ role = "button", name = "Restart" }):click()
    h.expect(ui:calls("mesh.session")[1].method).equals("reboot")
    h.service("mesh.session", { available = false })
    h.expect(ui:find({ role = "button", name = "Turn Off" }).disabled).truthy()
    h.expect(ui:text()).contains("Power control is not available")
    h.expect(ui:diagnostics()).count(0)
end)

test("the desktop starts pinned applications and names the file manager", function(h)
    local ui = mount(h, "desktop")
    h.expect(ui:text()).contains("My Computer").contains("Control Panel")
    ui:find({ role = "button", name = "My Computer" }):click()
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("org.gnome.Nautilus")
    h.expect(ui:diagnostics()).count(0)
end)

test("Enter on the clock opens the calendar and presses nothing in it", function(h)
    local ui = mount(h, "taskbar")
    ui:find({ ref = "xpClock" }):press("Enter")
    h.advance(300)
    h.expect(ui:all({ class = "xp-cal-today" })).count(1)
    h.expect(ui:accessibility_issues()).count(0)
end)

local function note(id, fields)
    local item = { id = id, app_name = "Mail", app_icon = "", image = "", summary = "Message " .. id, body = "", urgency = 1, actions = {}, time = os.time(), popup = true }
    for key, value in fields or {} do item[key] = value end
    return item
end

test("the tray opens the inbox without dismissing or exposing private banners", function(h)
    local ui = mount(h, "taskbar")
    h.service("mesh.notifications", { banner_content = "hide", group_by_app = true, notifications = {
        note(7, { body = "Confidential", actions = { { key = "reply", label = "Reply" } } }),
        note(5),
    } })
    h.advance(500)
    h.expect(ui:text()).contains("Notification details hidden").lacks("Confidential").lacks("Reply")
    ui:find({ ref = "xpNotices" }):tap()
    h.advance(500)
    h.expect(ui:popups()).count(1)
    h.expect(ui:calls("mesh.notifications")).count(0)
    h.expect(ui:text()).contains("Mail · 1/2").contains("Confidential")
    ui:find({ role = "button", name = "Reply" }):click()
    h.expect(ui:calls("mesh.notifications")[1].args).equals({ id = 7, action = "reply" })
    ui:find({ role = "button", name = "Clear all" }):click()
    h.expect(ui:calls("mesh.notifications")[2].method).equals("clear")
    h.service("mesh.notifications", { notifications = {} })
    h.advance(300)
    ui:press("Escape")
    h.advance(500)
    h.expect(ui:popups()).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("a notification opens one balloon over its tray icon", function(h)
    local ui = mount(h, "taskbar")
    h.expect(#ui:popups()).equals(0)
    h.service("mesh.notifications", { notifications = {
        note(8, { body = "Lunch at noon?", actions = { { key = "default", label = "Open" }, { key = "reply", label = "Reply" } } }),
        note(7),
    } })
    h.advance(600)
    h.expect(#ui:popups()).equals(1)
    h.expect(ui:text()).contains("Message 8").contains("Lunch at noon?").contains("Reply")
    h.expect(ui:find({ ref = "xpNotices" }).visible).equals(true)

    ui:find({ class = "xp-balloon-action" }):tap()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls[1].args.action).equals("reply")

    h.service("mesh.notifications", { notifications = { note(7) } })
    h.advance(200)
    h.expect(ui:find({ class = "xp-balloon-title" }).text).equals("Message 7")
    ui:find({ role = "button", name = "Close" }):tap()
    h.expect(ui:calls("mesh.notifications")[2].method).equals("dismiss")

    h.service("mesh.notifications", { notifications = {} })
    h.advance(900)
    h.expect(#ui:popups()).equals(0)
    h.expect(ui:query({ ref = "xpNotices" })).missing()
    h.expect(ui:diagnostics()).count(0)
end)

test("calendar keyboard paging and reopening always offer a route back to today", function(h)
    local ui = mount(h, "taskbar")
    local function open()
        ui:find({ ref = "xpClock" }):press("Enter")
        h.advance(300)
    end
    local function month() return ui:find({ class = "xp-cal-title" }).text end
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
    h.expect(ui:find({ ref = "xpClock" }).focused).truthy()
    open()
    h.expect(month()).equals(current)
    h.expect(ui:diagnostics()).count(0)
end)

test("the calendar reads the first weekday from the shell locale", function(h)
    local ui = mount(h, "taskbar", { settings = { shell = { i18n = { first_day = "saturday" } } } })
    ui:find({ ref = "xpClock" }):tap()
    h.advance(300)
    local names = ui:all({ class = "xp-cal-name", hidden = true })
    h.expect(names[1].attrs.content).equals("Sat")
    h.expect(names[2].attrs.content).equals("Sun")
    h.expect(ui:diagnostics()).count(0)
end)

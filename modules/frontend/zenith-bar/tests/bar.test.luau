local test = require("mesh.test")

local function services()
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            active_window = { title = "Quarterly notes", app_id = "editor" },
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 0 } },
        },
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.bluetooth"] = { powered = true },
        ["mesh.weather"] = { temperature = 21, unit = "C", location = "Bratislava", condition = "clear" },
    }
end

local function labels(ui, class)
    local list = {}
    for _, node in ui:all({ class = class }) do
        list[#list + 1] = node.attrs["aria-label"]
    end
    return list
end

local function open_calendar(h, ui)
    h.advance(600)
    ui:find({ ref = "zenithClock" }):tap()
end

test("workspace dots follow the window manager and focus on click", function(h)
    local ui = h.mount({ services = services() })
    local dots = ui:all({ class = "ws" })
    h.expect(dots).count(5)
    h.expect(dots[1].name).equals("Workspace 1")
    h.expect(dots[1].pressed).falsy()
    h.expect(dots[2].pressed).truthy()
    h.service("mesh.wm", { active_workspace = 1 })
    dots = ui:all({ class = "ws" })
    h.expect(dots[1].pressed).truthy()
    h.expect(dots[2].pressed).falsy()
    dots[3]:click()
    local calls = ui:calls("mesh.wm")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("focus_workspace")
    h.expect(calls[1].args.id).equals(3)
    h.expect(ui:diagnostics()).count(0)
end)

test("the slots prop sets the shortest workspace run", function(h)
    local ui = h.mount({ services = services(), props = { slots = 3 } })
    h.expect(ui:all({ class = "ws" })).count(3)
    h.service("mesh.wm", { workspaces = { { id = 6, name = "", windows = 1 } } })
    h.expect(ui:all({ class = "ws" })).count(6)
end)

test("the active window title follows focus and can be turned off", function(h)
    local ui = h.mount({ services = services() })
    h.expect(ui:text()).contains("Quarterly notes")
    h.service("mesh.wm", { active_window = { title = "Terminal", app_id = "term" } })
    h.expect(ui:text()).contains("Terminal").lacks("Quarterly notes")
    h.service("mesh.wm", { active_window = h.none })
    h.expect(ui:query({ class = "window-title" })).missing()
end)

test("the window title stays hidden when the preference is off", function(h)
    local ui = h.mount({ services = services(), props = { show_window = false } })
    h.expect(ui:query({ class = "window-title" })).missing()
end)

test("status glyphs name the network, Bluetooth and battery", function(h)
    local ui = h.mount({ services = services() })
    h.expect(labels(ui, "status-glyph")).equals({ "Attic · 55%", "Bluetooth on", "Battery 64%" })
    h.service("mesh.network", { kind = "ethernet" })
    h.service("mesh.bluetooth", { powered = false })
    h.service("mesh.power", { charging = true, level = 70 })
    h.expect(labels(ui, "status-glyph")).equals({ "Wired connection", "Bluetooth off", "Charging, 70%" })
    h.service("mesh.network", { kind = "none" })
    h.service("mesh.bluetooth", { available = false })
    h.service("mesh.power", { charging = false, level = 0, energy_full_watt_hours = 0 })
    h.expect(labels(ui, "status-glyph")).equals({ "Offline" })
end)

test("a low battery is marked until it charges", function(h)
    local ui = h.mount({ services = services() })
    h.expect(ui:all({ class = "status-low" })).count(0)
    h.service("mesh.power", { level = 9 })
    h.expect(ui:all({ class = "status-low" })).count(1)
    h.service("mesh.power", { charging = true })
    h.expect(ui:all({ class = "status-low" })).count(0)
end)

test("the clock opens a calendar that pages through months", function(h)
    local ui = h.mount({ services = services() })
    h.expect(ui:query({ class = "month-text" })).missing()
    open_calendar(h, ui)
    local shell = ui:find({ class = "shell" }).rect
    local next_button = ui:find({ role = "button", name = "Next month" }).rect
    h.expect(shell.width).above(next_button.x + next_button.width)
    h.expect(ui:find({ class = "date" }).attrs["aria-label"]).contains(os.date("%B", h.now()))
    h.expect(ui:find({ class = "month-text" }).text).contains(os.date("%B", h.now()))
    h.expect(ui:text()).contains("21°C").contains("Mo")
    h.expect(ui:find({ class = "weather" }).attrs["aria-label"]).equals("21°C, Bratislava")
    h.expect(ui:find({ class = "cell-today" }).text).equals(tostring(tonumber(os.date("%d", h.now()))))
    local month = ui:find({ class = "month-text" }).text
    ui:find({ role = "button", name = "Next month" }):click()
    h.expect(ui:find({ class = "month-text" }).text).differs(month)
    ui:find({ class = "month-label" }):click()
    h.expect(ui:find({ class = "month-text" }).text).equals(month)
    ui:find({ role = "button", name = "Previous month" }):click()
    h.expect(ui:find({ class = "month-text" }).text).differs(month)
    h.expect(ui:diagnostics()).count(0)
end)

test("the calendar drops the weather when the service goes away", function(h)
    local ui = h.mount({ services = services() })
    open_calendar(h, ui)
    h.service("mesh.weather", { temperature = 4 })
    h.expect(ui:text()).contains("4°C").lacks("21°C")
    h.service("mesh.weather", { available = false })
    h.expect(ui:query({ class = "weather-temp" })).missing()
end)

test("the calendar's button shows the dashboard and closes the panel", function(h)
    local ui = h.mount({ services = services() })
    open_calendar(h, ui)
    ui:find({ class = "dashboard" }):click()
    h.expect(ui:surface_requests("show")[1].surface).equals("@mesh/zenith-dashboard")
    h.expect(ui:popups()[1].closing).truthy()
end)

test("the notification button opens the waiting notifications", function(h)
    local state = services()
    state["mesh.notifications"] = { notifications = {
        { id = 7, app_name = "Mail", summary = "Lunch at noon", body = "" },
    } }
    local ui = h.mount({ services = state })
    h.advance(600)
    ui:find({ class = "dnd-button" }):tap()
    h.expect(ui:text()).contains("Lunch at noon")
end)

test("the bar reads in Slovak", function(h)
    local ui = h.mount({ services = services(), settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:all({ class = "ws" })[1].name).equals("Pracovná plocha 1")
    h.expect(labels(ui, "status-glyph")).equals({ "Attic · 55 %", "Bluetooth zapnutý", "Batéria 64 %" })
    open_calendar(h, ui)
    h.expect(ui:text()).contains("Ut").contains("Otvoriť prehľad")
    h.expect(ui:diagnostics()).count(0)
end)

test("the calendar keeps its short labels in the selected weekday order", function(h)
    local ui = h.mount({
        services = services(),
        settings = { shell = { i18n = { locale = "sk", first_day = "saturday" } } },
    })
    open_calendar(h, ui)
    local names = ui:all({ class = "cell-head" })
    h.expect(names[1].text).equals("So")
    h.expect(names[2].text).equals("Ne")
    h.expect(names[3].text).equals("Po")
    h.expect(ui:diagnostics()).count(0)
end)

local function open_tips(ui)
    local open = {}
    for _, popup in ui:popups() do
        if not popup.closing and popup.kind ~= "tooltip" then open[#open + 1] = popup end
    end
    return open
end

test("a hovered control grows its label out of the bar after a moment", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    ui:find({ ref = "zenithSettings" }):hover()
    h.advance(200)
    h.expect(open_tips(ui)).count(0)
    h.advance(400)
    local tips = open_tips(ui)
    h.expect(tips).count(1)
    h.expect(ui:find({ class = "label", text = "Settings" }).visible).truthy()
    -- Moving on retargets the open tip at once.
    ui:find({ ref = "zenithBattery" }):hover()
    h.advance(50)
    h.expect(ui:find({ class = "label" }).text).equals("Battery 64%")
    -- The tip starts at the bar's edge, not at the control's.
    h.expect(ui:find({ class = "body" }).surface).exists()
    ui:leave()
    h.advance(800)
    h.expect(open_tips(ui)).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("a press hides the control's tip and no built-in tooltip remains", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    ui:find({ ref = "zenithClock" }):hover()
    h.advance(600)
    h.expect(ui:find({ class = "label" }).text).contains("2")
    ui:find({ ref = "zenithClock" }):tap()
    h.advance(400)
    h.expect(ui:query({ class = "label" })).missing()
    for _, node in ui:all({ role = "button" }) do
        if node.surface == nil and node.attrs.title ~= nil then
            h.expect(node.attrs["data-tooltip-disabled"]).equals("true")
        end
    end
    h.expect(ui:diagnostics()).count(0)
end)

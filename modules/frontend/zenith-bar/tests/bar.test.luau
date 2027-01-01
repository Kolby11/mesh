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

local function status(ui)
    local list = { ui:find({ ref = "zenithLinks" }).attrs["aria-label"] }
    local battery = ui:query({ class = "battery" })
    if battery and not battery.hidden then list[#list + 1] = battery.attrs["aria-label"] end
    return list
end

local function open_calendar(h, ui)
    h.advance(600)
    ui:find({ ref = "zenithClock" }):hover()
    h.advance(200)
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
    h.expect(status(ui)).equals({ "Attic · 55%, Bluetooth on", "Battery 64%" })
    h.service("mesh.network", { kind = "ethernet" })
    h.service("mesh.bluetooth", { powered = false })
    h.service("mesh.power", { charging = true, level = 70 })
    h.expect(status(ui)).equals({ "Wired connection, Bluetooth off", "Charging, 70%" })
    h.service("mesh.network", { kind = "none" })
    h.service("mesh.bluetooth", { available = false })
    h.service("mesh.power", { charging = false, level = 0, energy_full_watt_hours = 0 })
    h.expect(status(ui)).equals({ "Offline" })
end)

test("a low battery is marked until it charges", function(h)
    local ui = h.mount({ services = services() })
    h.expect(ui:all({ class = "battery-low" })).count(0)
    h.service("mesh.power", { level = 9 })
    h.expect(ui:all({ class = "battery-low" })).count(1)
    h.service("mesh.power", { charging = true })
    h.expect(ui:all({ class = "battery-low" })).count(0)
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
    h.expect(ui:surface_requests("show")[1].surface).equals("@zenith/dashboard")
    h.expect(ui:popups()[1].closing).truthy()
end)

test("the notification button opens the waiting notifications", function(h)
    local state = services()
    state["mesh.notifications"] = { notifications = {
        { id = 7, app_name = "Mail", summary = "Lunch at noon", body = "" },
    } }
    local ui = h.mount({ services = state })
    h.advance(600)
    h.expect(ui:find({ class = "quick-count", hidden = true }).attrs.content).equals("1")
    ui:find({ ref = "zenithInbox" }):hover()
    h.advance(200)
    h.expect(ui:text()).contains("Lunch at noon")
    h.expect(ui:find({ class = "panel" }).surface).exists()
    h.expect(ui:diagnostics()).count(0)
end)

test("one button opens the volume and brightness sliders", function(h)
    local state = services()
    state["mesh.audio"] = { available = true, percent = 40, muted = false }
    state["mesh.brightness"] = { available = true, level = 70 }
    local ui = h.mount({ services = state })
    h.advance(600)
    h.expect(ui:query({ role = "slider" })).missing()
    ui:find({ ref = "zenithLevels" }):hover()
    h.advance(200)
    h.expect(ui:text()).contains("40%").contains("70%")
    h.expect(ui:all({ role = "slider" })).count(2)
    ui:find({ class = "glyph-button" }):click()
    h.expect(ui:calls("mesh.audio")[1].method).equals("set_muted")
    h.service("mesh.brightness", { available = false })
    h.expect(ui:text()).contains("Unavailable")
    h.expect(ui:diagnostics()).count(0)
end)

test("the bar reads in Slovak", function(h)
    local ui = h.mount({ services = services(), settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:all({ class = "ws" })[1].name).equals("Pracovná plocha 1")
    h.expect(status(ui)).equals({ "Attic · 55 %, Bluetooth zapnutý", "Batéria 64 %" })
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
    ui:find({ ref = "zenithSettings" }):hover()
    h.advance(600)
    h.expect(ui:find({ class = "label" }).text).equals("Settings")
    ui:find({ ref = "zenithSettings" }):tap()
    h.advance(400)
    h.expect(ui:query({ class = "label" })).missing()
    for _, node in ui:all({ role = "button" }) do
        if node.surface == nil and node.attrs.title ~= nil then
            h.expect(node.attrs["data-tooltip-disabled"]).equals("true")
        end
    end
    h.expect(ui:diagnostics()).count(0)
end)

test("hovering opens one drawer at a time and leaving closes it", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    ui:find({ ref = "zenithClock" }):hover()
    h.advance(60)
    h.expect(open_tips(ui)).count(0)
    h.advance(140)
    h.expect(open_tips(ui)).count(1)
    ui:find({ ref = "zenithPower" }):hover()
    h.advance(50)
    h.expect(ui:query({ role = "button", name = "Suspend" })).missing()
    h.advance(80)
    h.expect(open_tips(ui)).count(1)
    h.expect(ui:find({ role = "button", name = "Suspend" }).surface).exists()
    ui:leave()
    h.advance(900)
    h.expect(open_tips(ui)).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("a pointer that only crosses a control opens nothing", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    ui:find({ ref = "zenithInbox" }):hover()
    h.advance(60)
    ui:find({ ref = "zenithBattery" }):hover()
    h.advance(300)
    h.expect(ui:query({ class = "dnd-panel" })).missing()
end)

test("a drawer opens from the keyboard", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    ui:find({ ref = "zenithLevels" }):focus()
    ui:press("Enter")
    h.advance(50)
    h.expect(ui:text()).contains("Brightness")
    h.expect(ui:diagnostics()).count(0)
end)

test("the power drawer runs its actions and closes", function(h)
    local with_session = services()
    with_session["mesh.session"] = {}
    local ui = h.mount({ services = with_session })
    h.advance(600)
    ui:find({ ref = "zenithPower" }):hover()
    h.advance(200)
    ui:find({ role = "button", name = "Suspend" }):click()
    h.expect(ui:calls("mesh.session")[1].method).equals("suspend")
    h.advance(900)
    h.expect(open_tips(ui)).count(0)
end)

test("a drawer closes soon after the pointer leaves, and stays when it returns", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    ui:find({ ref = "zenithLevels" }):hover()
    h.advance(200)
    ui:leave()
    h.advance(100)
    ui:find({ ref = "zenithLevels" }):hover()
    h.advance(600)
    h.expect(open_tips(ui)).count(1)
    ui:leave()
    h.advance(250)
    h.expect(open_tips(ui)).count(0)
end)

test("dragging a slider out of its drawer keeps the drawer open", function(h)
    local with_levels = services()
    with_levels["mesh.brightness"] = { available = true, percent = 50 }
    local ui = h.mount({ services = with_levels })
    h.advance(600)
    ui:find({ ref = "zenithLevels" }):hover()
    h.advance(700)
    ui:find({ role = "slider", name = "Brightness" }):drag_by(400, 0)
    h.advance(250)
    h.expect(open_tips(ui)).count(1)
end)

test("a pointer that leaves before the drawer opens can come back", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    ui:find({ ref = "zenithLevels" }):hover()
    h.advance(50)
    ui:leave()
    h.advance(50)
    ui:find({ ref = "zenithLevels" }):hover()
    h.advance(200)
    h.expect(open_tips(ui)).count(1)
end)

test("the drawer controls reach the screen edge", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    for _, ref in { "zenithClock", "zenithLinks", "zenithLevels", "zenithInbox", "zenithPower" } do
        h.expect(ui:find({ ref = ref }).rect.width).equals(52)
    end
end)

test("a brushed control's late close leaves the next hover alone", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    ui:find({ ref = "zenithClock" }):hover()
    h.advance(50)
    ui:leave()
    h.advance(300)
    ui:find({ ref = "zenithLinks" }):hover()
    h.advance(300)
    h.expect(open_tips(ui)).count(1)
end)

test("a brushed control's late close does not hold another drawer open", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    ui:find({ ref = "zenithLinks" }):hover()
    h.advance(50)
    ui:find({ ref = "zenithClock" }):hover()
    h.advance(250)
    h.expect(open_tips(ui)).count(1)
    ui:leave()
    h.advance(700)
    h.expect(open_tips(ui)).count(0)
end)

test("the way from a control into its drawer may cross the control above", function(h)
    local with_levels = services()
    with_levels["mesh.brightness"] = { available = true, percent = 50 }
    local ui = h.mount({ services = with_levels })
    h.advance(600)
    ui:find({ ref = "zenithLevels" }):hover()
    h.advance(700)
    local above = ui:find({ ref = "zenithLinks" }).rect
    ui:hover(above.x + 44, above.y + above.height - 6)
    h.advance(48)
    ui:find({ role = "slider", name = "Brightness" }):hover()
    h.advance(700)
    h.expect(open_tips(ui)).count(1)
    h.expect(ui:find({ role = "slider", name = "Brightness" }).surface).exists()
    h.expect(ui:find({ ref = "zenithLevels" }).classes).contains("drawer-open")
end)

test("a drawer opens from either edge of the bar", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    local inbox = ui:find({ ref = "zenithInbox" }).rect
    for _, x in { 0, 51 } do
        ui:hover(x, inbox.y + inbox.height / 2)
        h.advance(200)
        h.expect(open_tips(ui)).count(1)
        ui:leave()
        h.advance(900)
        h.expect(open_tips(ui)).count(0)
    end
end)

test("a drawer closed with Escape opens on the next hover", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    local levels = ui:find({ ref = "zenithLevels" })
    levels:focus()
    levels:hover()
    h.advance(200)
    h.expect(open_tips(ui)).count(1)
    ui:press("Escape")
    h.advance(700)
    h.expect(open_tips(ui)).count(0)
    ui:leave()
    h.advance(100)
    ui:find({ ref = "zenithLevels" }):hover()
    h.advance(200)
    h.expect(open_tips(ui)).count(1)
end)

test("a press in a drawer does not keep it once the pointer is gone", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    ui:find({ ref = "zenithInbox" }):hover()
    h.advance(700)
    ui:find({ class = "panel" }):tap()
    ui:leave()
    h.advance(1200)
    h.expect(open_tips(ui)).count(0)
    ui:find({ ref = "zenithInbox" }):hover()
    h.advance(200)
    h.expect(open_tips(ui)).count(1)
end)

test("only the open drawer's control is marked", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    ui:find({ ref = "zenithLinks" }):hover()
    h.advance(30)
    ui:find({ ref = "zenithLevels" }):hover()
    h.advance(200)
    h.expect(ui:all({ class = "drawer-open" })).count(1)
    h.expect(ui:find({ class = "drawer-open" }).ref).equals("zenithLevels")
    ui:leave()
    h.advance(250)
    h.expect(ui:all({ class = "drawer-open" })).count(0)
end)

test("drawer controls grow no label; the battery and settings do", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    for _, ref in { "zenithClock", "zenithLinks", "zenithLevels", "zenithInbox", "zenithPower" } do
        ui:find({ ref = ref }):hover()
        h.advance(900)
        h.expect(ui:query({ class = "label" })).missing()
        for _, popup in ui:popups() do h.expect(popup.kind).differs("tooltip") end
        ui:leave()
        h.advance(900)
    end
    ui:find({ ref = "zenithBattery" }):hover()
    h.advance(600)
    h.expect(ui:find({ class = "label" }).text).equals("Battery 64%")
end)

test("the battery sits last with its charge", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    local battery = ui:find({ ref = "zenithBattery" })
    local power = ui:find({ ref = "zenithPower" }).rect
    h.expect(battery.rect.y + 1).above(power.y + power.height)
    h.expect(battery.role).equals("image")
    local function value() return ui:find({ class = "battery-value", hidden = true }) end
    h.expect(value().attrs.content).equals("64%")
    h.service("mesh.power", { level = 100, charging = true })
    h.expect(value().attrs.content).equals("100%")
    h.expect(value().rect.x + 1).above(0)
    h.expect(value().rect.x + value().rect.width).below(53)
    h.service("mesh.power", { level = 5, charging = false })
    h.expect(value().attrs.content).equals("5%")
    h.expect(ui:all({ class = "battery-low" })).count(1)
end)

local STACK = { "zenithApps", "zenithWindow", "zenithClock", "zenithLinks", "zenithLevels", "zenithInbox", "zenithSwitcher", "zenithSettings", "zenithPower", "zenithBattery" }

local function crowded(h, height, slots)
    local state = services()
    state["mesh.wm"].workspaces = { { id = slots, name = "", windows = 1 } }
    state["mesh.audio-devices"] = { available = true, microphone_active = true, camera_active = true }
    local ui = h.mount({ services = state, output = { width = 1280, height = height } })
    h.advance(600)
    return ui
end

for _, height in { 1080, 800, 768, 720 } do
    test("ten workspaces, a capture indicator and a battery fit a " .. height .. " px screen", function(h)
        local ui = crowded(h, height, 10)
        h.expect(ui:all({ class = "ws" })).count(10)
        local bottom = 0
        local parts = { ui:find({ class = "workspaces" }), ui:find({ class = "capture-status" }) }
        for _, ref in STACK do
            parts[#parts + 1] = ui:query({ ref = ref })
        end
        table.sort(parts, function(a, b) return a.rect.y < b.rect.y end)
        for _, part in parts do
            h.expect(part.rect.y + 1).above(bottom)
            bottom = part.rect.y + part.rect.height
        end
        h.expect(bottom).below(height + 1)
        h.expect(ui:find({ ref = "zenithApps" }).rect.height).equals(38)
        h.expect(ui:find({ ref = "zenithSettings" }).rect.height).equals(36)
        h.expect(ui:find({ ref = "zenithBattery" }).rect.height).equals(36)
        local dots = ui:all({ class = "ws" })
        local run = ui:find({ class = "workspaces" }).rect
        h.expect(dots[10].rect.y + dots[10].rect.height).below(run.y + run.height + 1)
        h.expect(ui:diagnostics()).count(0)
    end)
end

test("the window title shortens, then leaves, before anything is pushed off", function(h)
    local ui = crowded(h, 1080, 10)
    h.expect(ui:find({ class = "window-slot" }).rect.height).equals(150)
    ui = crowded(h, 800, 5)
    local slot = ui:find({ class = "window-slot" }).rect.height
    h.expect(slot).above(47)
    h.expect(slot).below(150)
    ui = crowded(h, 800, 10)
    h.expect(ui:query({ class = "window-slot" })).missing()
    h.expect(ui:find({ ref = "zenithWindow" }).rect.height).equals(38)
    ui = crowded(h, 720, 10)
    h.expect(ui:query({ ref = "zenithWindow" })).missing()
end)

test("the active pill follows the tightened workspace slots", function(h)
    local ui = crowded(h, 720, 10)
    h.service("mesh.wm", { active_workspace = 10 })
    h.advance(600)
    local dot = ui:all({ class = "ws" })[10].rect
    local pill = ui:find({ class = "ws-pill", hidden = true })
    h.expect(dot.height).equals(20)
    h.expect(pill.attrs.style or "").contains("180px")
end)

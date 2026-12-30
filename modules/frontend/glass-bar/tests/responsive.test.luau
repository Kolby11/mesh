local test = require("mesh.test")

test("the clock remains visible without a recorder on wide and narrow bars", function(h)
    for _, width in { 1600, 1000 } do
        local ui = h.mount({ width = width })
        h.expect(ui:find({ ref = "glassCalendar" })).exists()
        h.expect(ui:query({ ref = "glassRecorder" })).missing()
        h.expect(ui:all({ class = "bar-extra" })).count(width == 1600 and 2 or 0)
    end
end)

test("the weather pill's name has no dangling separator without a place", function(h)
    local function named(location)
        local ui = h.mount({ width = 1600, services = { ["mesh.weather"] = {
            available = true, location = location, condition = "cloudy", temperature = 7,
        } } })
        return ui:find({ class = "weather" }).attrs["aria-label"]
    end
    h.expect(named("")).equals("Cloudy")
    h.expect(named("Bratislava")).equals("Bratislava · Cloudy")
end)

local function busy_services()
    local spaces, tray = {}, {}
    for id = 1, 12 do
        spaces[id] = { id = id, name = tostring(id), windows = 1 }
        tray[id] = { id = "tray-" .. id, application_id = "demo", title = "Tray " .. id, status = "Active",
            icon_name = "settings", category = "ApplicationStatus", attention_icon_name = "", overlay_icon_name = "",
            tooltip_title = "", tooltip_text = "", icon_theme_path = "", menu = "", item_is_menu = false }
    end
    return {
        ["mesh.wm"] = { available = true, active_workspace = 3, workspaces = spaces },
        ["mesh.tray"] = { available = true, items = tray },
        ["mesh.power"] = { available = true, level = 100, charging = true },
        ["mesh.audio"] = { available = true, percent = 100, muted = false },
        ["mesh.media"] = { available = true, playback_state = "playing", player = "p",
            title = "A title far longer than the pill has room for", artist = "Band" },
        ["mesh.weather"] = { available = true, location = "Bratislava", condition = "cloudy", temperature = -12 },
    }
end

for _, width in { 380, 600, 781, 800, 980, 981, 1000, 1101, 1280 } do
    test("the islands stay apart and on a " .. width .. " px bar with ten workspaces", function(h)
        local ui = h.mount({ width = width, output = { width = width, height = 800 }, services = busy_services(),
            settings = { shell = { i18n = { locale = "de" } } } })
        h.advance(1000)
        ui:find({ ref = "focusTrigger" }):tap()
        h.advance(400)
        ui:find({ class = "focus-main" }):click()
        ui:press("Escape")
        h.advance(600)
        h.expect(ui:find({ class = "focus-left" }).visible).equals(true)
        local buttons = {}
        for _, button in ui:all({ role = "button" }) do
            if button.visible and button.surface == nil then buttons[#buttons + 1] = button end
        end
        h.expect(#buttons).above(15)
        for index, button in buttons do
            local rect = button.rect
            h.expect(rect.x >= 0 and rect.x + rect.width <= width).equals(true)
            for other = index + 1, #buttons do
                local next_rect = buttons[other].rect
                local across = math.min(rect.x + rect.width, next_rect.x + next_rect.width) - math.max(rect.x, next_rect.x)
                local down = math.min(rect.y + rect.height, next_rect.y + next_rect.height) - math.max(rect.y, next_rect.y)
                h.expect(across <= 1 or down <= 1).equals(true)
            end
        end
        h.expect(ui:diagnostics()).count(0)
    end)
end

test("the calendar, controls and notifications fit a 380 px output", function(h)
    local ui = h.mount({ width = 380, output = { width = 380, height = 800 } })
    h.advance(1000)
    ui:find({ ref = "glassCalendar" }):tap()
    h.advance(800)
    local shell = ui:find({ class = "date-shell" }).rect
    h.expect(shell.width).below(381)
    local panel = ui:find({ class = "date-panel" }).rect
    for _, ref in { "calendarPrevious", "calendarNext" } do
        local button = ui:find({ ref = ref }).rect
        h.expect(button.x >= panel.x and button.x + button.width <= panel.x + panel.width).equals(true)
    end
    h.expect(ui:query({ class = "notice-column" })).missing()
    ui:press("Escape")
    h.advance(600)

    ui:find({ ref = "glassControls" }):tap()
    h.advance(800)
    h.expect(ui:find({ class = "control-shell" }).rect.width).below(381)
    ui:find({ ref = "glassNotices" }):tap()
    h.advance(800)
    h.expect(ui:find({ class = "notices-shell" }).rect.width).below(381)
    h.expect(ui:find({ class = "notice-column" })).exists()
    h.expect(ui:diagnostics()).count(0)
end)

test("the calendar keeps its notifications beside it on a wide output", function(h)
    local ui = h.mount({ width = 1600 })
    h.advance(1000)
    ui:find({ ref = "glassCalendar" }):tap()
    h.advance(800)
    h.expect(ui:find({ class = "notice-column" }).rect.width).above(300)
    h.expect(ui:find({ class = "date-panel" }).rect.width).equals(760)
end)

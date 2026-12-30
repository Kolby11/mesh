local test = require("mesh.test")

test("the bar mounts its default items without diagnostics in both languages", function(h)
    for _, locale in { "en", "sk" } do
        local ui = h.mount({ settings = { shell = { i18n = { locale = locale } } } })
        h.advance(1000)
        h.expect(ui:find({ class = "center-cluster" }).rect.width).above(0)
        h.expect(#ui:all({ role = "button" })).above(0)
        h.expect(ui:diagnostics()).count(0)
    end
end)

test("the centered clock opens the calendar within the active navigation bar", function(h)
    local ui = h.mount({ theme = "@mesh/material", width = 1366 })
    h.advance(500)
    local clock = ui:find({ ref = "clockButton" })
    local position = clock.rect
    clock:press("Enter")
    h.advance(300)
    h.expect(ui:popups()).count(1)
    h.expect(ui:find({ ref = "clockButton" }).rect).equals(position)
    local month = ui:find({ class = "clock-month" }).text
    ui:press("PageDown")
    h.expect(ui:find({ class = "clock-month" }).text).differs(month)
    ui:press("Escape")
    h.advance(300)
    h.expect(ui:popups()).count(0)
    h.expect(ui:find({ ref = "clockButton" }).focused).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("the navigation bar can rebind the clock popup's month shortcut", function(h)
    local ui = h.mount({
        width = 1366,
        settings = { shell = { keyboard = { surface_shortcuts = {
            ["@mesh/navigation-bar#test"] = { calendar_next = { key = "n" } },
        } } } },
    })
    h.advance(500)
    ui:find({ ref = "clockButton" }):press("Enter")
    h.advance(300)
    local month = ui:find({ class = "clock-month" }).text
    ui:press("PageDown")
    h.expect(ui:find({ class = "clock-month" }).text).equals(month)
    ui:press("n")
    h.expect(ui:find({ class = "clock-month" }).text).differs(month)
    h.expect(ui:diagnostics()).count(0)
end)

test("the exported calendar takes its date from the embedding clock", function(h)
    local ui = h.mount({ fixture = "date-card.mesh" })
    local function count()
        return #ui:all({ class = "clock-day" }) - #ui:all({ class = "clock-muted" })
    end
    h.expect(ui:find({ class = "clock-month" }).text).equals("February 2024")
    h.expect(count()).equals(29)
    ui:find({ role = "button", name = "Change month" }):click()
    h.expect(ui:find({ class = "clock-month" }).text).equals("February 2025")
    h.expect(count()).equals(28)
    h.expect(ui:diagnostics()).count(0)
end)

local function crowded(width)
    local spaces = {}
    for id = 1, 12 do spaces[id] = { id = id, name = tostring(id), windows = 1 } end
    return { width = width, output = { width = width, height = 800 }, services = {
        ["mesh.wm"] = { available = true, active_workspace = 3, workspaces = spaces,
            active_window = { title = "A window title far longer than its region of the bar", app_id = "firefox", class = "firefox" } },
        ["mesh.power"] = { available = true, level = 100, charging = true },
        ["mesh.audio"] = { available = true, percent = 100, muted = false },
    } }
end

for _, width in { 380, 721, 800, 1100, 1366 } do
    test("the clock stays clear of both sides on a crowded " .. width .. " px bar", function(h)
        local ui = h.mount(crowded(width))
        h.advance(1000)
        local clock = ui:find({ ref = "clockButton" }).rect
        local function clear_of(rect)
            return rect.x + rect.width <= clock.x + 1 or rect.x >= clock.x + clock.width - 1
        end
        local start = ui:find({ class = "status-cluster" }).rect
        h.expect(start.x + start.width <= clock.x).equals(true)
        for _, button in ui:all({ role = "button" }) do
            if button.visible and button.ref ~= "clockButton" and button.surface == nil then
                local rect = button.rect
                -- The start region cuts off what it has no room for.
                local shown = rect.x + rect.width <= start.x + start.width or rect.x >= clock.x
                h.expect(not shown or clear_of(rect)).equals(true)
                h.expect(rect.x + rect.width <= width).equals(true)
            end
        end
        -- The title's box gives way to the workspaces, and its text ends with it.
        local title = ui:query({ class = "window-title-row" })
        if title and title.visible and title.rect.x < start.x + start.width then
            h.expect(title.rect.x + title.rect.width <= clock.x).equals(true)
        end
        h.expect(ui:diagnostics()).count(0)
    end)
end

test("the active workspace's marker sits on its number inside the strip", function(h)
    local ui = h.mount(crowded(1366))
    h.advance(1000)
    local strip = ui:find({ class = "workspace-list" }).rect
    local marker = ui:find({ class = "ws-active-indicator", hidden = true }).rect
    local active = ui:find({ class = "ws-btn-active" }).rect
    h.expect(marker.y).equals(active.y)
    h.expect(marker.y + marker.height <= strip.y + strip.height).equals(true)
end)

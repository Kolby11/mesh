local test = require("mesh.test")

local function wm(id)
    return {
        available = true,
        active_workspace = id,
        workspaces = { { id = 1, windows = 1 }, { id = 2, windows = 1 } },
    }
end

test("crossing the open calendar keeps the active workspace pill settled", function(h)
    local ui = h.mount({ width = 1600, theme = "@glass/liquid-theme", services = { ["mesh.wm"] = wm(1) } })
    h.advance(1000)
    h.service("mesh.wm", wm(2))
    h.advance(800)
    local clock = ui:find({ ref = "glassCalendar" })
    clock:tap()
    h.advance(800)
    local panel = ui:find({ ref = "calendarNext" })
    ui:leave()
    panel:hover()
    h.advance(450)
    ui:leave(panel.surface)
    clock:hover()
    h.advance(1)
    h.expect(ui:popups()[1].kind).equals("popover")
    h.expect(ui:all({ class = "ws" })[2].classes).contains("ws-active")

    -- The layout stays full width even when a replayed transform shrinks
    -- the painted pill. Its far edge must still accept a click this frame.
    local pill = ui:find({ class = "ws-active" }).rect
    ui:tap(pill.x + pill.width - 4, pill.y + pill.height / 2)
    local calls = ui:calls("mesh.wm")
    h.expect(calls[#calls].method).equals("focus_workspace")
    h.expect(ui:diagnostics()).count(0)
end)

test("calendar weekday initials and local dates honor the shell preference", function(h)
    local ui = h.mount({
        width = 1600,
        theme = "@glass/liquid-theme",
        settings = { shell = { i18n = { locale = "sk", first_day = "saturday" } } },
        services = { ["mesh.wm"] = wm(1) },
    })
    h.advance(600)
    ui:find({ ref = "glassCalendar" }):tap()
    h.advance(600)
    local names = ui:all({ class = "cal-weekday" })
    h.expect(names[1].text).equals("S")
    h.expect(names[2].text).equals("N")
    h.expect(names[3].text).equals("P")
    h.expect(ui:find({ class = "cal-today-label" }).text).equals(tostring(os.date("*t", h.now()).day))
    ui:find({ ref = "calendarNext" }):click()
    h.expect(ui:query({ class = "cal-today-label" })).missing()
    ui:find({ class = "cal-today-button" }):click()
    h.expect(ui:all({ class = "cal-today-label" })).count(1)
    h.expect(ui:diagnostics()).count(0)
end)

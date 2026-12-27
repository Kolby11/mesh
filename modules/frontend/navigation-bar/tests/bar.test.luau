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

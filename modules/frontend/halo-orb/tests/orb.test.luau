local test = require("mesh.test")

test("the orb and its assigned keyboard shortcut toggle the same launcher", function(h)
    local ui = h.mount({ settings = { shell = { keyboard = { key_priority = "z" } } } })
    ui:press("z")
    ui:find({ role = "button", name = "Applications" }):tap()
    local requests = ui:surface_requests("toggle")
    h.expect(requests).count(2)
    h.expect(requests[1].surface).equals("@mesh/radial-launcher")
    h.expect(requests[2].surface).equals("@mesh/radial-launcher")
    h.expect(ui:diagnostics()).count(0)
end)

test("a narrow Slovak dock keeps Settings and the profile switcher in reach", function(h)
    local ui = h.mount({
        output = { width = 360, height = 800 },
        scale = 1.25,
        settings = { shell = { i18n = { locale = "sk" } } },
    })
    local orb = ui:find({ role = "button", name = "Aplikácie" }).rect
    local settings = ui:find({ class = "tool", name = "Nastavenia" })
    local switcher = ui:find({ class = "switcher-slot" }).rect
    h.expect(orb.x).above(0)
    h.expect(settings.rect.x).above(orb.x + orb.width)
    h.expect(switcher.x + switcher.width).below(361)
    settings:press("Enter")
    h.expect(ui:surface_requests("toggle")[1].surface).equals("@mesh/settings")
end)

test("the minute tick updates the time without shifting the launcher", function(h)
    local ui = h.mount()
    local clock = ui:find({ class = "clock-time" }).text
    local orb = ui:find({ class = "orb" }).rect
    h.advance(61000)
    h.expect(ui:find({ class = "clock-time" }).text ~= clock).truthy()
    h.expect(ui:find({ class = "orb" }).rect.x).equals(orb.x)
end)

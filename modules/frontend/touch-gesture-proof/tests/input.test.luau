local test = require("mesh.test")

test("pointer activation announces a result and keeps the gesture pad name stable", function(h)
    local ui = h.mount()
    local pad = { role = "button", name = "Test input" }
    local result = { class = "proof-status" }
    h.expect(ui:find(result).text).equals("Waiting for input")
    ui:find(pad):tap()
    h.expect(ui:find(result).text).equals("Button activated")
    h.expect(ui:find(result).attrs["aria-live"]).equals("polite")
    h.expect(ui:find(pad).focusable).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("the Slovak pad is reachable and activatable from the keyboard", function(h)
    local ui = h.mount({ settings = { shell = { i18n = { locale = "sk" } } } })
    local pad = { role = "button", name = "Vyskúšať vstup" }
    ui:press("Tab")
    h.expect(ui:find(pad).focused).truthy()
    ui:press("Enter")
    h.expect(ui:text()).contains("Tlačidlo aktivované")
    h.expect(ui:accessibility_issues({ keyboard = true })).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

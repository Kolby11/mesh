local test = require("mesh.test")

test("a primary action takes its accessible name from its label and accepts keyboard focus", function(h)
    local ui = h.mount({ props = { label = "Apply", variant = "primary" } })
    local action = ui:find({ role = "button", class = "glass-button-primary", name = "Apply" })
    action:focus()
    h.expect(ui:find({ role = "button" }).focused).equals(true)
    h.expect(ui:query({ class = "glass-button-glyph" })).missing()
    h.expect(ui:diagnostics()).count(0)
end)

test("an active icon-only button keeps a spoken name and a square target", function(h)
    local ui = h.mount({
        props = { icon = "settings", aria_label = "Nastavenia", active = true, variant = "ghost" },
        scale = 1.25,
    })
    local button = ui:find({ role = "button", class = "glass-button-icon", name = "Nastavenia" })
    h.expect(button.pressed).equals(true)
    h.expect(button.rect.width).equals(button.rect.height)
    h.expect(button.rect.height).above(32)
    h.expect(ui:find({ class = "glass-button-glyph" }).attrs.name).equals("settings")
    h.expect(ui:query({ class = "glass-button-label" })).missing()
end)

test("disabled controls stay visible outside the tab order", function(h)
    local ui = h.mount({ props = { label = "Delete", variant = "danger", disabled = true } })
    local button = ui:find({ role = "button", name = "Delete", class = "glass-button-danger" })
    h.expect(button.disabled).equals(true)
    ui:press("Tab")
    h.expect(ui:find({ role = "button" }).focused).equals(false)
end)

test("a hidden control has no active button", function(h)
    local ui = h.mount({ props = { label = "Reset", hidden = true } })
    h.expect(ui:query({ role = "button" })).missing()
end)

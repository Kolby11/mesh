local test = require("mesh.test")

test("the language ring wraps at English with exactly one selection", function(h)
    local ui = h.mount()
    local rows = ui:all({ role = "menuitemradio", hidden = true })
    h.expect(rows).count(3)
    for i, name in { "Korean", "English", "Slovak" } do
        h.expect(rows[i].attrs["aria-label"]).equals(name)
        h.expect(rows[i].attrs["aria-checked"]).equals(tostring(i == 2))
    end
    h.expect(ui:diagnostics()).count(0)
end)

test("the caption and selected option follow the active language", function(h)
    local ui = h.mount({ settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:find({ class = "language-caption", hidden = true }).text).equals("Slovenčina")
    local selected = ui:all({ role = "menuitemradio", hidden = true })[2]
    h.expect(selected.attrs["aria-checked"]).equals("true")
    h.expect(selected.attrs["aria-label"]).equals("Slovenčina")
end)

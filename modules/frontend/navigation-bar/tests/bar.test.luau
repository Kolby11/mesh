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

local test = require("mesh.test")

test("the tall clock follows the 12-hour setting", function(h)
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 }, props = { modern = true }, settings = { shell = { i18n = { hour_cycle = "h12" } } } })
    h.advance(500)
    h.expect(ui:all({ class = "digits" })[1].text).equals(os.date("%I", h.now()))
end)

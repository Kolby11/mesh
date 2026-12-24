local test = require("mesh.test")

test("the filter ignores case outside ASCII", function(h)
    local ui = h.mount({ settings = { shell = { i18n = { locale = "sk" } } } })
    ui:find({ ref = "search" }):type("KLÁVESOVÝCH")
    h.expect(#ui:all({ class = "row" })).above(0)
end)

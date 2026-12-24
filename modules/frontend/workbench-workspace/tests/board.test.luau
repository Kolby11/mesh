local test = require("mesh.test")

test("the shadow board yields to the tools on a short board", function(h)
    local ui = h.mount({ output = { width = 1366, height = 768 } })
    h.advance(400)
    h.expect(ui:find({ class = "board-rack", hidden = true }).visible).equals(false)
    h.expect(ui:find({ class = "board-tools" }).visible).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

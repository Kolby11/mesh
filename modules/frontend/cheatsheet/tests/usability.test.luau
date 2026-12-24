local test = require("mesh.test")

test("the backdrop is announced as what it does", function(h)
    local ui = h.mount({})
    h.expect(ui:find({ class = "scrim" }).name).equals("Close")
end)

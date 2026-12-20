local test = require("mesh.test")

test("paper-page uses edge-neutral margin copy", function(h)
    local ui = h.mount({ output = { width = 1920, height = 1080 } })
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:text()).contains("Everything else waits in the margin.")
    h.expect(ui:text()).lacks("left margin")
end)

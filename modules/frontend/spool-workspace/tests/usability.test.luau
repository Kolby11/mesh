local test = require("mesh.test")

test("a track index pad says where it seeks", function(h)
    local ui = h.mount({ width = 1366 })
    h.expect(ui:query({ role = "button", name = "Seek to 25% of the track" })).exists()
end)

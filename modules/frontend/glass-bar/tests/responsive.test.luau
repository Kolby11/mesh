local test = require("mesh.test")

test("a narrow host width hides the center cluster", function(h)
    local wide = h.mount({ width = 1600 })
    h.expect(wide:query({ class = "cluster-center" })).exists()
    local narrow = h.mount({ width = 1000 })
    h.expect(narrow:query({ class = "cluster-center" })).missing()
end)

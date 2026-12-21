local test = require("mesh.test")

test("the clock remains visible without a recorder on wide and narrow bars", function(h)
    for _, width in { 1600, 1000 } do
        local ui = h.mount({ width = width })
        h.expect(ui:find({ ref = "glassCalendar" })).exists()
        h.expect(ui:query({ ref = "glassRecorder" })).missing()
        h.expect(ui:all({ class = "bar-extra" })).count(width == 1600 and 2 or 0)
    end
end)

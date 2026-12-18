local test = require("mesh.test")

test("workspace phases tab in workspace order before the face controls", function(h)
    local ui = h.mount()
    local phases = ui:all({ class = "moon-phase" })
    h.expect(#phases >= 1).truthy()
    for position, phase in phases do
        h.expect(phase.attrs.tabindex).equals(tostring(position))
    end
end)

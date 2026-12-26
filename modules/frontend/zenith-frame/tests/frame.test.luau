local test = require("mesh.test")

test("the frame canvas leaves the desktop opening free", function(h)
    local ui = h.mount({ theme = "@mesh/zenith", output = { width = 1280, height = 720 } })
    local opening = ui:find({ class = "opening", hidden = true }).rect
    h.expect(opening.width).above(1100)
    h.expect(opening.height).above(650)
    h.expect(ui:diagnostics()).count(0)
end)

for _, edge in { "top", "bottom", "left", "right" } do
    test("the " .. edge .. " frame strip follows the placed edge", function(h)
        local ui = h.mount({
            theme = "@mesh/zenith", props = { strip = true },
            settings = { ["@mesh/zenith-frame#test"] = { surface = { anchor = edge } } },
            output = { width = 1280, height = 720 },
        })
        local rect = ui:find({ class = "strip", hidden = true }).rect
        local vertical = edge == "left" or edge == "right"
        h.expect(vertical and rect.width or rect.height).equals(10)
        h.expect(ui:all({ class = "peek", hidden = true })).count(edge == "top" and 1 or 0)
    end)
end

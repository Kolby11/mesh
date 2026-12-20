local test = require("mesh.test")

test("phosphor-workspace flips drawer padding to the right side on edge: right", function(h)
    local left_ui = h.mount({
        output = { width = 1920, height = 1080 },
    })
    h.expect(left_ui:diagnostics()).count(0)
    local left_drawer = left_ui:find({ class = "lab-drawer" }).rect
    local left_panel = left_ui:find({ class = "lab-panel" }).rect
    h.expect(left_panel.x - left_drawer.x).equals(12)

    local right_ui = h.mount({
        settings = {
            ["@mesh/phosphor-workspace#test"] = { surface = { anchor = "right" } },
        },
        output = { width = 1920, height = 1080 },
    })
    h.expect(right_ui:diagnostics()).count(0)
    local right_drawer = right_ui:find({ class = "lab-drawer" }).rect
    local right_panel = right_ui:find({ class = "lab-panel" }).rect
    h.expect(right_panel.x - right_drawer.x).equals(0)
    h.expect((right_drawer.x + right_drawer.width) - (right_panel.x + right_panel.width)).equals(12)
end)

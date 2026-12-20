local test = require("mesh.test")

test("zenith-osd aligns its drawer to the left edge when mirrored", function(h)
    local right_ui = h.mount({
        output = { width = 1920, height = 1080 },
    })
    h.expect(right_ui:diagnostics()).count(0)
    local right_panel = right_ui:find({ class = "panel" }).rect
    local right_fillet = right_ui:all({ class = "fillet" })[1].rect
    -- On the right edge (align-items: flex-end), the fillet sits flush to the panel's right side.
    h.expect(math.abs((right_fillet.x + right_fillet.width) - (right_panel.x + right_panel.width))).below(1)

    local left_ui = h.mount({
        settings = {
            ["@mesh/zenith-osd#test"] = { surface = { anchor = "left" } },
        },
        output = { width = 1920, height = 1080 },
    })
    h.expect(left_ui:diagnostics()).count(0)
    local left_panel = left_ui:find({ class = "panel" }).rect
    local left_fillet = left_ui:all({ class = "fillet" })[1].rect
    -- On the left edge (align-items: flex-start), the fillet sits flush to the panel's left side.
    h.expect(math.abs(left_fillet.x - left_panel.x)).below(1)
end)

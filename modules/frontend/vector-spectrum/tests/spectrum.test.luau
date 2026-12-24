local test = require("mesh.test")

local function values(ui)
    return ui:find({ class = "levels", hidden = true }).attrs.values
end

test("the spectrum follows the visualizer and falls back to a silent baseline", function(h)
    local ui = h.mount({ services = { ["mesh.visualizer"] = { available = true, active = false, bars = { 0.5 } } } })
    local silent = values(ui)
    h.service("mesh.visualizer", { active = true, bars = { 0.25, 0.75, 1 } })
    h.advance(50)
    h.expect(values(ui)).differs(silent)
    h.service("mesh.visualizer", { active = false })
    h.advance(50)
    h.expect(values(ui)).equals(silent)
    h.expect(ui:diagnostics()).count(0)
end)

test("without a visualizer the baseline is shown at the size the props give", function(h)
    local ui = h.mount({ props = { width = "300px", height = "40px" } })
    local rect = ui:find({ class = "meter", hidden = true }).rect
    h.expect({ rect.width, rect.height }).equals({ 300, 40 })
    h.expect(ui:diagnostics()).count(0)
end)

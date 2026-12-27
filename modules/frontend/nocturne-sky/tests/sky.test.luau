local test = require("mesh.test")

test("the two star fields meet without a seam on a fractional scale output", function(h)
    local ui = h.mount({ output = { width = 1481, height = 833 }, scale = 1.25 })
    local halves = ui:all({ class = "sky-half", hidden = true })
    h.expect(halves).count(2)
    local left, right = halves[1].rect, halves[2].rect
    h.expect(left.width).above(739)
    h.expect(left.x).equals(0)
    h.expect(left.x + left.width).equals(right.x)
    h.expect(right.x + right.width).equals(1481)
    h.expect(right.height).equals(833)
    h.expect(ui:find({ class = "sky-haze", hidden = true }).rect.width).equals(1481)
    h.expect(ui:diagnostics()).count(0)
end)

test("portrait outputs keep every twinkling star above the mountains", function(h)
    local ui = h.mount({ output = { width = 391, height = 844 } })
    h.advance(1125)
    local mountains = ui:all({ class = "sky-ridge", hidden = true })
    h.expect(mountains).count(2)
    local horizon = ui:find({ class = "sky-ridge-far", hidden = true }).rect
    h.expect(horizon.width).equals(391)
    h.expect(horizon.y + horizon.height).equals(844)
    local stars = ui:all({ class = "sky-twinkle", hidden = true })
    h.expect(stars).count(6)
    for _, star in ipairs(stars) do
        h.expect(star.rect.x).above(0)
        h.expect(star.rect.x + star.rect.width).below(391)
        h.expect(star.rect.y).above(0)
        h.expect(star.rect.y + star.rect.height).below(horizon.y)
    end
    h.expect(ui:accessibility_issues()).count(0)
end)

local test = require("mesh.test")

test("the wood grain tiles meet at the centre of an odd width screen", function(h)
    local ui = h.mount({ output = { width = 1111, height = 621 }, scale = 1.25 })
    local panels = ui:all({ class = "room-slats", hidden = true })
    h.expect(panels).count(2)
    local first, last = panels[1].rect, panels[2].rect
    h.expect(first.x).equals(0)
    h.expect(first.width).above(554)
    h.expect(first.x + first.width).equals(last.x)
    h.expect(last.x + last.width).equals(1111)
    h.expect(first.height).equals(621)
    h.expect(last.height).equals(621)
    h.expect(ui:diagnostics()).count(0)
end)

test("portrait lighting extends behind the bar and dock", function(h)
    local ui = h.mount({
        output = { width = 390, height = 844 },
        safe_area = { top = 40, bottom = 64 },
    })
    for _, layer in ipairs({ "room-wall", "room-lamp", "room-shade" }) do
        local box = ui:find({ class = layer, hidden = true }).rect
        h.expect(box.x).equals(0)
        h.expect(box.y).equals(0)
        h.expect(box.width).equals(390)
        h.expect(box.height).equals(844)
    end
    h.expect(ui:accessibility_issues()).count(0)
end)

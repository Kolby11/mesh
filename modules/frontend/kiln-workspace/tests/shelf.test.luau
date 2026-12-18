local test = require("mesh.test")

-- The shelf's pots sit on an arc, so they never share a row for Tab; explicit
-- tabindex keeps traversal in shelf order.

test("shelf controls carry unique positive tab positions in shelf order", function(h)
    local ui = h.mount({ props = { view = "shelf" } })
    local seen, count = {}, 0
    for _, class in { "kiln-pot", "kiln-cup", "kiln-jar" } do
        for _, node in ui:all({ class = class, tag = "button" }) do
            local index = tonumber(node.attrs.tabindex)
            h.expect(index).truthy()
            h.expect(seen[index]).missing()
            seen[index] = true
            count = count + 1
        end
    end
    h.expect(count).equals(12)
    local apps = ui:all({ class = "kiln-pot", tag = "button" })[1]
    h.expect(apps.attrs.tabindex).equals("1")
    local cups = ui:all({ class = "kiln-cup" })
    h.expect(#cups).equals(5)
    for position, cup in cups do
        h.expect(cup.attrs.tabindex).equals(tostring(position + 1))
    end
end)

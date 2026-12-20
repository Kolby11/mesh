local test = require("mesh.test")
test("probe popover", function(h)
    local ui = h.mount({ theme = "@mesh/material" })
    local closed = ui:all({ role = "menuitemradio" })
    ui:find({ ref = "themeButton" }):press("Enter")
    h.advance(400)
    local out = { "closed=" .. #closed }
    for _, o in ui:all({ role = "menuitemradio" }) do
        table.insert(out, string.format("%s vis=%s focused=%s checked=%s", o.name, tostring(o.visible), tostring(o.focused), tostring(o.checked)))
    end
    error(table.concat(out, " | "))
end)

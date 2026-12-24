local test = require("mesh.test")

local function inside(inner, outer)
    return inner.x >= outer.x and inner.x + inner.width <= outer.x + outer.width
end

for _, cycle in { "h12", "h23" } do
    test("the clock bubble holds the " .. cycle .. " time", function(h)
        local ui = h.mount({ props = { view = "bubbles" }, settings = { shell = { i18n = { hour_cycle = cycle } } } })
        h.advance(1500)
        local time = ui:find({ class = "sorbet-clock-time" })
        local face = ui:find({ class = "sorbet-face-clock" })
        h.expect(time.text).matches(if cycle == "h12" then "%d:%d%d.+[AP]M$" else "^%d%d:%d%d$")
        h.expect(time.rect.width).above(0)
        h.expect(inside(time.rect, face.rect)).truthy()
        h.expect(ui:find({ class = "sorbet-b-clock" }).attrs["aria-label"]).contains(time.text)
        h.expect(ui:diagnostics()).count(0)
    end)
end

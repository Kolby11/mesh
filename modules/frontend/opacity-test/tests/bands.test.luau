local test = require("mesh.test")

test("the opacity reference has four ordered white fills and no blur", function(h)
    local ui = h.mount({ width = 480, output = { width = 480, height = 720 } })
    h.expect(ui:find({ role = "heading" }).name).equals("Opacity without blur")
    local bands = ui:all({ class = "band" })
    h.expect(bands).count(4)
    local last = -1
    for index, opacity in { "0.05", "0.15", "0.3", "0.5" } do
        local band = bands[index]
        h.expect(band.rect.y).above(last)
        h.expect(band.rect.width).above(200)
        h.expect(band.rect.x + band.rect.width <= 480).truthy()
        h.expect(band.attrs.style).contains("rgba(255,255,255," .. opacity .. ")")
        last = band.rect.y + band.rect.height
    end
    h.expect(ui:all({ class = "blurred" })).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("opacity labels follow the locale at fractional scale", function(h)
    local ui = h.mount({ settings = { shell = { i18n = { locale = "sk" } } }, scale = 1.5 })
    h.expect(ui:text()).contains("Krytie bez rozmazania").contains("Biela · krytie 5 %").contains("Biela · krytie 50 %")
    h.expect(ui:accessibility_issues()).count(0)
end)

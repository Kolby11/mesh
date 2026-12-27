local test = require("mesh.test")

test("the four translucent bands leave the final opaque reference unblurred", function(h)
    local ui = h.mount({ width = 480, output = { width = 480, height = 720 } })
    h.expect(ui:find({ role = "heading" }).name).equals("Backdrop blur")
    local blurred = ui:all({ class = "blurred" })
    h.expect(blurred).count(4)
    local last = -1
    for index, color in { "red", "green", "blue", "amber", "solid" } do
        local band = ui:find({ class = "band-" .. color })
        if index <= 4 then h.expect(blurred[index].key).equals(band.key) end
        h.expect(band.rect.y).above(last)
        h.expect(band.rect.width).above(200)
        h.expect(band.rect.x + band.rect.width <= 480).truthy()
        last = band.rect.y + band.rect.height
    end
    h.expect(last <= 720).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("the Slovak legend identifies the lowest tint and the opaque control", function(h)
    local ui = h.mount({ settings = { shell = { i18n = { locale = "sk" } } }, scale = 1.25 })
    h.expect(ui:text()).contains("Rozmazanie pozadia").contains("Červená · krytie 5 %").contains("Nepriehľadná vzorka · 100 %")
    h.expect(ui:accessibility_issues()).count(0)
end)

local test = require("mesh.test")

test("the title block's time fits its cell in the 12-hour cycle", function(h)
    local ui = h.mount({ props = { part = "title" }, settings = { shell = { i18n = { hour_cycle = "h12" } } } })
    h.advance(300)
    local time = ui:find({ class = "tb-time" })
    h.expect(time.text).matches("[AP]M$")
    local cell = ui:all({ class = "tb-fixed", hidden = true })[1]
    h.expect(time.rect.x + time.rect.width <= cell.rect.x + cell.rect.width).truthy()
    -- "12:00 PM" is the widest time the cell has to hold.
    h.expect(cell.rect.width - 18 >= time.rect.width / utf8.len(time.text) * 8).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

for _, height in { 768, 1080 } do
    test("the drawing sheet mounts at " .. height, function(h)
        local ui = h.mount({ props = { part = "sheet" }, output = { width = height == 768 and 1366 or 1920, height = height } })
        h.advance(300)
        h.expect(ui:find({ class = "cs-drawing", hidden = true })).exists()
        h.expect(ui:diagnostics()).count(0)
    end)
end

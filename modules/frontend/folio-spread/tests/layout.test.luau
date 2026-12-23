local test = require("mesh.test")

for _, width in {1280, 1366, 1600, 1920} do
    test("masthead fits at " .. width, function(h)
        local ui = h.mount({ width = width, output = { width = width, height = 768 }, theme = "@mesh/gruvbox-folio" })
        h.advance(200)
        h.expect(ui:diagnostics()).count(0)
        local clock = ui:find({ class = "folio-clock" }).rect
        local date = ui:find({ class = "folio-masthead-side" }).rect
        h.expect(clock.x + clock.width <= date.x).equals(true)
        local visible = 0
        for _, weather in ui:all({ class = "folio-weather" }) do
            if weather.visible then
                visible += 1
                local masthead = ui:find({ class = "folio-masthead" }).rect
                h.expect(weather.rect.x + weather.rect.width <= masthead.x + masthead.width).equals(true)
                h.expect(date.x + date.width <= weather.rect.x).equals(true)
            end
        end
        h.expect(visible).equals(1)
        local attribution = ui:find({ class = "folio-attribution" }).rect
        h.expect(attribution.y + attribution.height <= 768 - 64).equals(true)
    end)
end

local test = require("mesh.test")

test("the place name clears the widget's edit toggle", function(h)
    for _, width in { 1920, 1366, 780 } do
        local ui = h.mount({ width = width, output = { width = width, height = 1080 } })
        h.advance(800)
        local place = ui:find({ class = "weather-location" }).rect
        local toggle = ui:all({ class = "widget-edit" })[2].rect
        h.expect(place.y).above(toggle.y + toggle.height - 1)
    end
end)

local test = require("mesh.test")

test("a second operator replaces the first", function(h)
    local ui = h.mount({ props = { variant = "blackbox" } })
    h.advance(500)
    for _, key in { "5", "+", "+", "×", "3", "=" } do
        ui:find({ role = "button", name = key }):click()
    end
    h.expect(ui:find({ class = "output" }).text).equals("15")
end)

test("a long place name stays on the weather card", function(h)
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 }, props = { variant = "anserin" }, services = {
        ["mesh.weather"] = { location = string.rep("Bratislava ", 8), temperature = 3, unit = "C", condition = "clear" },
    } })
    h.advance(500)
    local place = ui:find({ class = "place" }).rect
    h.expect(place.x + place.width).below(1326)
end)

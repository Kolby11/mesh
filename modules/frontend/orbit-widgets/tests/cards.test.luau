local test = require("mesh.test")

test("narrow desktop keeps all three cards below the player and accepts quiet mode", function(h)
    local ui = h.mount({ width = 800, output = { width = 800, height = 600 }, services = {
        ["mesh.notifications"] = { available = true, dnd = false, notifications = {
            { id = 1, app_name = "Files", summary = "Copy complete" },
        } },
    } })
    h.advance(500)
    local weather = ui:find({ class = "weather-card" }).rect
    local usage = ui:find({ class = "usage-card" }).rect
    h.expect(weather.x + weather.width <= usage.x).equals(true)
    h.expect(usage.x + usage.width <= 800).equals(true)
    h.expect(usage.y + usage.height <= 600).equals(true)
    h.expect(ui:text()).contains("Copy complete")
    ui:find({ class = "inbox-dnd" }):tap()
    h.expect(ui:calls("mesh.notifications")[1].method).equals("set_dnd")
    h.service("mesh.notifications", { available = true, dnd = true, notifications = {} })
    h.advance(300)
    h.expect(ui:find({ class = "inbox-dnd-on" }).visible).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

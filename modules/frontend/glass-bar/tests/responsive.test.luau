local test = require("mesh.test")

test("the clock remains visible without a recorder on wide and narrow bars", function(h)
    for _, width in { 1600, 1000 } do
        local ui = h.mount({ width = width })
        h.expect(ui:find({ ref = "glassCalendar" })).exists()
        h.expect(ui:query({ ref = "glassRecorder" })).missing()
        h.expect(ui:all({ class = "bar-extra" })).count(width == 1600 and 2 or 0)
    end
end)

test("the weather pill's name has no dangling separator without a place", function(h)
    local function named(location)
        local ui = h.mount({ width = 1600, services = { ["mesh.weather"] = {
            available = true, location = location, condition = "cloudy", temperature = 7,
        } } })
        return ui:find({ class = "weather" }).attrs["aria-label"]
    end
    h.expect(named("")).equals("Cloudy")
    h.expect(named("Bratislava")).equals("Bratislava · Cloudy")
end)

local test = require("mesh.test")

local function services()
    return {
        ["mesh.theme"] = { backdrop_image = "/tmp/walls/Space/nebula.png" },
        ["mesh.wallpapers"] = {
            available = true,
            directory = "/tmp/walls",
            wallpapers = {
                { path = "/tmp/walls/Cozy/cabin.png", name = "Warm Cabin", thumbnail = "", panorama = "", color = "#e88b48" },
                { path = "/tmp/walls/Space/nebula.png", name = "Colorful Spiral Galaxy", thumbnail = "", panorama = "", color = "#9a6be2" },
                { path = "/tmp/walls/Nature/forest.png", name = "Misty Pines", thumbnail = "", panorama = "", color = "#58b878" },
            },
        },
    }
end

test("the slice picker shows categories, filters by search and color, and applies the centered card", function(h)
    local ui = h.mount({ services = services(), output = { width = 1440, height = 900 } })
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:text()).contains("All").contains("Cozy").contains("Space").contains("Nature")
    h.expect(ui:find({ class = "card-caption-text" }).text).equals("Colorful Spiral Galaxy")

    ui:find({ role = "button", name = "Cozy" }):click()
    h.expect(ui:find({ class = "card-caption-text" }).text).equals("Warm Cabin")

    ui:find({ role = "button", name = "All" }):click()
    ui:find({ ref = "search" }):type("Pines")
    h.expect(ui:find({ class = "card-caption-text" }).text).equals("Misty Pines")

    ui:find({ class = "card-center" }):click()
    local calls = ui:calls("mesh.theme")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_backdrop_image")
    h.expect(calls[1].args.path).equals("/tmp/walls/Nature/forest.png")
    h.expect(ui:surface_requests("hide")[1].surface).equals("@wallpaper/slice")
    h.expect(ui:diagnostics()).count(0)
end)

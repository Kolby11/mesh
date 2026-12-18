local test = require("mesh.test")

local function apps(count)
    local list = {}
    for index = 1, count do
        list[index] = { id = "app" .. index, name = "App " .. index, icon = "", pinned = true, running = false, focused = false, windows = 0 }
    end
    return list
end

local function slots(ui)
    return #ui:all({ class = "pocket-app" })
end

test("six apps fill the dock with no more cue", function(h)
    local ui = h.mount({ props = { view = "home" }, services = { ["mesh.apps"] = { apps = apps(6) } } })
    h.expect(slots(ui)).equals(6)
    h.expect(#ui:all({ class = "pocket-app-more-chip" })).equals(0)
end)

test("apps beyond the sixth are counted by a more chip", function(h)
    local ui = h.mount({ props = { view = "home" }, services = { ["mesh.apps"] = { apps = apps(9) } } })
    h.expect(slots(ui)).equals(7)
    h.expect(ui:find({ class = "pocket-app-more-count" }).text).equals("+3")
    h.expect(ui:find({ class = "pocket-app-more" }).attrs["aria-label"]).equals("3 more apps in the Apps drawer")
end)

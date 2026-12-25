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
    local chip = ui:find({ role = "button", name = "Show all 9 apps" })
    h.expect(chip.focusable).equals(true)
end)

test("activating the more chip with Enter opens the Apps drawer with every app", function(h)
    local ui = h.mount({ props = { view = "home" }, services = { ["mesh.apps"] = { apps = apps(9) } } })
    local chip = ui:find({ role = "button", name = "Show all 9 apps" })
    chip:focus()
    chip:press("Enter")
    h.advance(500)
    h.expect(#ui:popups()).equals(1)
    h.expect(#ui:all({ class = "pocket-launch-cell" })).equals(9)
end)

test("tapping the more chip opens the Apps drawer with every app", function(h)
    local ui = h.mount({ props = { view = "home" }, services = { ["mesh.apps"] = { apps = apps(9) } } })
    ui:find({ role = "button", name = "Show all 9 apps" }):tap()
    h.advance(500)
    h.expect(#ui:popups()).equals(1)
    h.expect(#ui:all({ class = "pocket-launch-cell" })).equals(9)
end)

test("tapping an app button launches that app", function(h)
    local ui = h.mount({ props = { view = "home" }, services = { ["mesh.apps"] = { apps = apps(3) } } })
    ui:all({ class = "pocket-app" })[2]:tap()
    local calls = ui:calls("mesh.apps")
    h.expect(#calls).equals(1)
    h.expect(calls[1].method).equals("activate")
end)

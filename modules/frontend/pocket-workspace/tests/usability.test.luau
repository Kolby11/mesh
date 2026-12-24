local test = require("mesh.test")
local function app(id, name, running)
    return { id = id, name = name, icon = "", pinned = false, running = running == true, focused = false, windows = 0 }
end

test("launcher search ignores case outside ASCII", function(h)
    local list = { app("reader", "Čítačka") }
    for index = 1, 8 do
        list[#list + 1] = app("app" .. index, "App " .. index)
    end
    local ui = h.mount({ props = { view = "home" }, services = { ["mesh.apps"] = { apps = list } } })
    local chip = ui:find({ role = "button", name = "Show all 9 apps" })
    chip:focus()
    chip:press("Enter")
    h.advance(500)
    ui:find({ ref = "pocketLaunchSearch" }):type("čít")
    h.expect(ui:all({ class = "pocket-launch-cell" })).count(1)
end)

test("sound is not reported as on without an audio service", function(h)
    local ui = h.mount({ props = { view = "shade" } })
    h.expect(ui:find({ role = "button", name = "Sound" }).attrs["aria-pressed"]).equals("false")
end)

test("the lock clock is announced with its day period", function(h)
    local ui = h.mount({ props = { view = "home" }, settings = { shell = { i18n = { hour_cycle = "h12" } } } })
    local label = ui:find({ class = "pocket-lock" }).attrs["aria-label"]
    h.expect(string.find(label, "[AP]M") ~= nil).equals(true)
end)

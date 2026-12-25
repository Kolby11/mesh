local test = require("mesh.test")

local function apps(count)
    local list = {}
    for index = 1, count do list[index] = { id = "app" .. index, name = string.format("App %02d", index), icon = "" } end
    return list
end

test("app search opens the best match with Enter", function(h)
    local ui = h.mount({ width = 1000, output = { width = 1000, height = 720 }, services = {
        ["mesh.apps"] = { available = true, installed = { { id = "ff", name = "Firefox", icon = "" }, { id = "tf", name = "Tool for fire", icon = "" } } },
    } })
    h.advance(300)
    ui:find({ ref = "query" }):type("fire")
    h.advance(100)
    ui:press("Enter")
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("ff")
    h.expect(ui:surface_requests("hide")).count(1)
    h.expect(ui:diagnostics()).count(0)
end)

test("the arrows cross pages of the app grid", function(h)
    local ui = h.mount({ width = 1000, output = { width = 1000, height = 720 }, services = { ["mesh.apps"] = { available = true, installed = apps(10) } } })
    h.advance(300)
    h.expect(ui:all({ class = "tile" })).count(8)
    ui:press("ArrowDown")
    ui:press("ArrowDown")
    h.advance(100)
    h.expect(ui:all({ class = "tile" })).count(2)
    h.expect(ui:find({ role = "button", name = "App 09" }).attrs["aria-pressed"]).equals("true")
end)

test("the search reaches the other panels", function(h)
    local ui = h.mount({ width = 1000, output = { width = 1000, height = 720 }, services = { ["mesh.apps"] = { available = true, installed = {} }, ["mesh.session"] = { available = true } } })
    h.advance(300)
    ui:find({ ref = "query" }):type(">pow")
    h.advance(100)
    ui:press("Enter")
    h.advance(300)
    h.expect(ui:find({ role = "button", name = "suspend" })).exists()
end)

test("a wallpaper is chosen first and applied second", function(h)
    local ui = h.mount({ width = 1000, output = { width = 1000, height = 720 }, props = { panel = "wallpapers" }, services = {
        ["mesh.wallpapers"] = { available = true, directory = "/home/someone/walls", wallpapers = { { path = "/a.jpg", name = "a.jpg", thumbnail = "" }, { path = "/b.jpg", name = "b.jpg", thumbnail = "" } } },
    } })
    h.advance(300)
    h.expect(ui:text()).contains("~/walls")
    ui:find({ role = "button", name = "b.jpg" }):tap()
    h.advance(100)
    h.expect(ui:surface_requests("hide")).count(0)
    ui:find({ role = "button", name = "apply" }):tap()
    h.expect(ui:surface_requests("hide")).count(1)
end)

test("the power strip calls the session service", function(h)
    for name, method in { suspend = "suspend", ["log out"] = "logout", restart = "reboot", ["power off"] = "poweroff" } do
        local ui = h.mount({ props = { panel = "session" }, services = { ["mesh.session"] = { available = true } } })
        h.advance(300)
        ui:find({ role = "button", name = name }):click()
        h.expect(ui:calls("mesh.session")[1].method).equals(method)
    end
end)

test("the recorder strip pauses, stops and lists clips", function(h)
    local ui = h.mount({ width = 1000, output = { width = 1000, height = 720 }, props = { panel = "recorder" }, services = {
        ["mesh.recorder"] = { available = true, recording = true, started_at = 1, recordings = { { path = "/r.mp4", saved_at = 1766500000, bytes = 1048576 } } },
    } })
    h.advance(300)
    ui:find({ role = "button", name = "pause" }):click()
    ui:find({ role = "button", name = "next mic off" }):click()
    ui:find({ role = "button", name = "clips" }):click()
    h.advance(100)
    ui:find({ class = "clip" }):click()
    local calls = ui:calls("mesh.recorder")
    h.expect(calls[1].method).equals("pause")
    h.expect(calls[2].args.enabled).equals(true)
    h.expect(calls[3].args.path).equals("/r.mp4")
    h.expect(ui:diagnostics()).count(0)
end)

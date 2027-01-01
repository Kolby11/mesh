local test = require("mesh.test")

local function app(id, name)
    return { id = id, name = name, icon = "", running = false, pinned = false, windows = 0, focused = false }
end

local function services()
    return {
        ["mesh.apps"] = { installed = { app("files", "Files"), app("terminal", "Terminal"), app("text", "Text Editor") } },
    }
end

test("the launcher filters installed apps and launches the match", function(h)
    local ui = h.mount({ services = services() })
    h.advance(700)
    local search = ui:find({ ref = "search" })
    h.expect(search.rect).exists()
    search:type("text")
    h.advance(50)
    ui:press("Enter")
    h.advance(100)
    local calls = ui:calls("mesh.apps")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("activate")
    h.expect(calls[1].args.id).equals("text")
    h.expect(ui:surface_requests("hide")[1].surface).equals("@zenith/launcher")
    h.expect(ui:diagnostics()).count(0)
end)

test("leaving a hovered launcher hides it soon, and pressing inside holds it", function(h)
    local ui = h.mount({ services = services() })
    h.advance(700)
    local search = ui:find({ ref = "search" })
    ui:hover(search.rect.x + 20, search.rect.y + 10)
    h.advance(50)
    ui:leave()
    h.advance(250)
    h.expect(ui:surface_requests("hide")).count(1)

    ui:show()
    h.advance(700)
    ui:tap(search.rect.x + 20, search.rect.y + 10)
    h.advance(50)
    ui:leave()
    h.advance(300)
    h.expect(ui:surface_requests("hide")).count(1)
end)

test("switching between grid and list resizes the drawer and content together in one step", function(h)
    local ui = h.mount({ services = services(), output = { width = 1920, height = 1080 } })
    h.advance(700)
    local grid_drawer = ui:find({ class = "drawer" }).rect
    local grid_launcher = ui:find({ class = "launcher" }).rect
    h.expect(grid_launcher.width).equals(560)
    h.expect(grid_drawer.width).equals(650)

    ui:find({ role = "button", name = "List view" }):click()
    local list_drawer = ui:find({ class = "drawer" }).rect
    local list_launcher = ui:find({ class = "launcher" }).rect
    h.expect(list_launcher.width).equals(380)
    h.expect(list_drawer.width).equals(470)

    ui:find({ role = "button", name = "Grid view" }):click()
    local restored_drawer = ui:find({ class = "drawer" }).rect
    local restored_launcher = ui:find({ class = "launcher" }).rect
    h.expect(restored_launcher.width).equals(560)
    h.expect(restored_drawer.width).equals(650)
    h.expect(ui:diagnostics()).count(0)
end)


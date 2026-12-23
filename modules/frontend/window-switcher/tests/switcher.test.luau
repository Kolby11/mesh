local test = require("mesh.test")

local function app(id, name, fields)
    local entry = { id = id, name = name, icon = "", pinned = false, running = true, focused = false, windows = 1 }
    for key, value in fields or {} do
        entry[key] = value
    end
    return entry
end

local function desktop(h, options)
    local services = {
        ["mesh.apps"] = {
            apps = {
                app("org.gnome.Nautilus", "Files", { pinned = true, running = false, windows = 0 }),
                app("firefox", "Firefox", { windows = 2 }),
                app("kitty", "kitty", { focused = true }),
                app("org.gnome.TextEditor", "Text Editor"),
            },
        },
        ["mesh.wm"] = {
            active_workspace = 3,
            active_window = { title = "~/projects", class = "kitty" },
            workspaces = { { id = 3, name = "code", windows = 2 } },
        },
    }
    local mount = { services = services }
    for key, value in options or {} do mount[key] = value end
    return h.mount(mount)
end

local function names(ui)
    local list = {}
    for _, row in ui:all({ class = "row" }) do list[#list + 1] = row.name end
    return list
end

local function selected(ui)
    return ui:find({ class = "row-selected" }).name
end

test("running applications are rows with the focused one first", function(h)
    local ui = desktop(h)
    h.expect(names(ui)).equals({
        "kitty ~/projects code",
        "Firefox 2 windows",
        "Text Editor 1 window",
    })
    h.expect(ui:text()).contains("code").lacks("Files")
    h.expect(ui:find({ class = "row-current" }).name).contains("kitty")
    h.expect(selected(ui)).equals("Firefox 2 windows")
    h.expect(ui:diagnostics()).count(0)
end)

test("arrow keys cycle the selection and wrap", function(h)
    local ui = desktop(h)
    ui:press("ArrowDown")
    h.expect(selected(ui)).contains("Text Editor")
    ui:press("ArrowDown")
    h.expect(selected(ui)).contains("kitty")
    ui:press("ArrowUp")
    h.expect(selected(ui)).contains("Text Editor")
    h.expect(ui:find({ class = "row-selected" }).focused).truthy()
end)

test("Tab and Shift+Tab cycle the selection and wrap", function(h)
    local ui = desktop(h)
    ui:press("Tab")
    ui:press("Tab")
    h.expect(selected(ui)).contains("Text Editor")
    ui:press("Tab")
    h.expect(selected(ui)).contains("kitty")
    ui:press("Tab", { shift = true })
    h.expect(selected(ui)).contains("Text Editor")
end)

test("Enter switches to the selected application and hides", function(h)
    local ui = desktop(h)
    ui:press("Enter")
    local calls = ui:calls("mesh.apps")
    h.expect(calls).count(1)
    h.expect({ calls[1].method, calls[1].args, calls[1].status }).equals({ "activate", { id = "firefox" }, "completed" })
    h.expect(ui:surface_requests("hide")).count(1)
end)

test("clicking a row switches to it", function(h)
    local ui = desktop(h)
    ui:find({ role = "button", name = "Text Editor 1 window" }):click()
    h.expect(ui:calls("mesh.apps")[1].args).equals({ id = "org.gnome.TextEditor" })
    h.expect(ui:surface_requests("hide")).count(1)
end)

test("hovering a row leaves the keyboard selection alone", function(h)
    local ui = desktop(h)
    ui:press("ArrowDown")
    ui:find({ role = "button", name = "kitty ~/projects code" }):hover()
    h.expect(selected(ui)).contains("Text Editor")
    h.expect(ui:all({ class = "row-selected" })).count(1)
end)

test("Escape hides without switching", function(h)
    local ui = desktop(h)
    ui:press("Escape")
    h.expect(ui:calls("mesh.apps")).count(0)
    h.expect(ui:surface_requests("hide")).count(1)
end)

test("the selection follows a change of the focused application", function(h)
    local ui = desktop(h)
    ui:press("ArrowDown")
    h.service("mesh.apps", {
        apps = {
            app("firefox", "Firefox", { windows = 2, focused = true }),
            app("kitty", "kitty"),
        },
    })
    h.service("mesh.wm", { active_window = { title = "MESH", class = "firefox" } })
    h.expect(names(ui)).equals({ "Firefox MESH code", "kitty 1 window" })
    h.expect(selected(ui)).contains("kitty")
    h.advance(32)
    ui:press("Enter")
    h.expect(ui:calls("mesh.apps")[1].args).equals({ id = "kitty" })
end)

test("without a window manager the current row is still marked", function(h)
    local ui = h.mount({ services = { ["mesh.apps"] = { apps = { app("kitty", "kitty", { focused = true, windows = 3 }) } } } })
    h.expect(names(ui)).equals({ "kitty 3 windows Current" })
    h.expect(selected(ui)).contains("kitty")
end)

test("without open windows it says so", function(h)
    local ui = h.mount({ services = { ["mesh.apps"] = { apps = { app("firefox", "Firefox", { running = false, windows = 0 }) } } } })
    h.expect(ui:all({ class = "row" })).count(0)
    h.expect(ui:text()).contains("No open windows")
    ui:press("ArrowDown")
    ui:press("Escape")
    h.expect(ui:surface_requests("hide")).count(1)
    h.expect(ui:diagnostics()).count(0)
end)

test("rows are named in Slovak with plural forms", function(h)
    local ui = desktop(h, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(names(ui)).contains("Firefox 2 okná")
    h.expect(names(ui)).contains("Text Editor 1 okno")
    h.expect(ui:text()).contains("Prepnúť okno")
end)

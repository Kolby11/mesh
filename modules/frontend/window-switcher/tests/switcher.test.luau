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
    h.advance(400)
    local calls = ui:calls("mesh.apps")
    h.expect(calls).count(1)
    h.expect({ calls[1].method, calls[1].args, calls[1].status }).equals({ "activate", { id = "firefox" }, "completed" })
    h.expect(ui:surface_requests("hide")).count(1)
end)

test("clicking a row switches to it", function(h)
    local ui = desktop(h)
    ui:find({ role = "button", name = "Text Editor 1 window" }):click()
    h.advance(400)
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
    h.advance(400)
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
    h.advance(400)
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

local function window(id, app_id, title, workspace, order)
    return { id = id, app = app_id, title = title, workspace = workspace, focus_order = order, focused = order == 0 }
end

local function windowed(h, windows, options)
    local services = {
        ["mesh.apps"] = {
            apps = {
                app("firefox", "Firefox"),
                app("kitty", "Kitty Terminal", { focused = true, windows = 2 }),
                app("org.gnome.TextEditor", "Text Editor"),
            },
        },
        ["mesh.wm"] = {
            active_workspace = 1,
            active_window = { title = "~/src", class = "kitty" },
            workspaces = { { id = 1, name = "1", windows = 2 }, { id = 3, name = "code", windows = 2 } },
            windows = windows or {
                window("0xa", "kitty", "~/src", 1, 0),
                window("0xb", "kitty", "logs", 3, 1),
                window("0xc", "firefox", "MESH", 1, 2),
                window("0xd", "TextEditor", "notes.md", 3, 3),
            },
        },
    }
    local mount = { services = services }
    for key, value in options or {} do mount[key] = value end
    return h.mount(mount)
end

test("each window is a row in most recently used order", function(h)
    local ui = windowed(h)
    h.expect(names(ui)).equals({
        "~/src Kitty Terminal Workspace 1",
        "logs Kitty Terminal Workspace code",
        "MESH Firefox Workspace 1",
        "notes.md Text Editor Workspace code",
    })
    h.expect(ui:find({ class = "row-current" }).name).contains("~/src")
    h.expect(selected(ui)).contains("logs")
    h.expect(ui:find({ class = "row-selected" }).focused).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("the window selection wraps both ways", function(h)
    local ui = windowed(h)
    ui:press("ArrowUp")
    h.expect(selected(ui)).contains("~/src")
    ui:press("ArrowUp")
    h.expect(selected(ui)).contains("notes.md")
    ui:press("ArrowDown")
    h.expect(selected(ui)).contains("~/src")
end)

-- `service.wm.control` is an optional grant. The shell answers a denied call
-- without dispatching it, so no `mesh.wm` call means the grant is missing.
local function expect_switched(h, ui, id, app_id)
    h.advance(400)
    local focused = ui:calls("mesh.wm")
    if #focused > 0 then
        h.expect(focused).count(1)
        h.expect({ focused[1].method, focused[1].args, focused[1].status }).equals({ "focus_window", { id = id }, "completed" })
        h.expect(ui:calls("mesh.apps")).count(0)
    else
        h.expect(ui:calls("mesh.apps")).count(1)
        h.expect(ui:calls("mesh.apps")[1].args).equals({ id = app_id })
        h.expect(names(ui)).contains("Firefox 1 window")
    end
    h.expect(ui:surface_requests("hide")).count(1)
end

test("Enter on open goes back to the previous window", function(h)
    local ui = windowed(h)
    ui:press("Enter")
    expect_switched(h, ui, "0xb", "kitty")
end)

test("Enter focuses the window the selection moved to", function(h)
    local ui = windowed(h)
    ui:press("ArrowDown")
    ui:press("Enter")
    expect_switched(h, ui, "0xc", "firefox")
end)

test("a new title keeps the moved selection", function(h)
    local ui = windowed(h)
    ui:press("ArrowDown")
    h.service("mesh.wm", { windows = {
        window("0xa", "kitty", "make", 1, 0),
        window("0xb", "kitty", "logs", 3, 1),
        window("0xc", "firefox", "MESH", 1, 2),
    } })
    h.advance(32)
    h.expect(names(ui)[1]).contains("make")
    h.expect(selected(ui)).contains("MESH")
end)

test("closing the selected window selects its neighbour", function(h)
    local ui = windowed(h)
    ui:press("ArrowDown")
    h.service("mesh.wm", { windows = {
        window("0xa", "kitty", "~/src", 1, 0),
        window("0xb", "kitty", "logs", 3, 1),
        window("0xd", "TextEditor", "notes.md", 3, 2),
    } })
    h.advance(32)
    h.expect(selected(ui)).contains("notes.md")
    h.expect(ui:find({ class = "row-selected" }).focused).truthy()
    ui:press("Enter")
    expect_switched(h, ui, "0xd", "org.gnome.TextEditor")
end)

test("closing the last row while selected clamps the selection", function(h)
    local ui = windowed(h)
    ui:press("ArrowUp")
    ui:press("ArrowUp")
    h.expect(selected(ui)).contains("notes.md")
    h.service("mesh.wm", { windows = { window("0xa", "kitty", "~/src", 1, 0), window("0xb", "kitty", "logs", 3, 1) } })
    h.advance(32)
    h.expect(selected(ui)).contains("logs")
end)

test("another current window starts the selection over", function(h)
    local ui = windowed(h)
    ui:press("ArrowDown")
    h.service("mesh.wm", { windows = { window("0xc", "firefox", "MESH", 1, 0), window("0xa", "kitty", "~/src", 1, 1) } })
    h.advance(32)
    h.expect(selected(ui)).contains("~/src")
end)

test("Enter still goes back when the overlay took focus from the window", function(h)
    local unfocused = window("0xa", "kitty", "~/src", 1, 0)
    unfocused.focused = false
    local ui = windowed(h, { unfocused, window("0xb", "kitty", "logs", 3, 1) })
    h.expect(selected(ui)).contains("logs")
end)

test("on an empty workspace the most recent window is selected", function(h)
    local recent = window("0xb", "kitty", "logs", 3, 0)
    recent.focused = false
    local ui = windowed(h, { recent, window("0xc", "firefox", "MESH", 3, 1) })
    h.expect(selected(ui)).contains("logs")
    h.expect(ui:all({ class = "row-current" })).count(0)
end)

test("a window without a known application or workspace is still listed", function(h)
    local ui = windowed(h, { window("0xa", "mystery", "", nil, 0) })
    h.expect(names(ui)).equals({ "mystery" })
end)

test("no windows differs from no window list", function(h)
    local ui = windowed(h, {})
    h.expect(ui:all({ class = "row" })).count(0)
    h.expect(ui:text()).contains("No open windows")
    h.service("mesh.wm", { windows = h.none })
    h.expect(names(ui)).contains("Kitty Terminal ~/src 1")
    h.expect(names(ui)).contains("Firefox 1 window")
end)

test("window rows are named in Slovak", function(h)
    local ui = windowed(h, nil, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(names(ui)).contains("logs Kitty Terminal Plocha code")
end)

test("closing without switching forgets the moved selection", function(h)
    local ui = windowed(h)
    ui:press("ArrowDown")
    ui:press("Escape")
    h.advance(400)
    h.expect(selected(ui)).contains("logs")
end)

test("a minimized window says so and can be switched to", function(h)
    local hidden = window("0xb", "kitty", "logs", nil, 1)
    hidden.minimized = true
    local ui = windowed(h, { window("0xa", "kitty", "~/src", 1, 0), hidden, window("0xc", "firefox", "MESH", 1, 2) })
    h.expect(selected(ui)).contains("logs")
    h.expect(ui:text()).contains("Minimized")
    ui:press("Enter")
    expect_switched(h, ui, "0xb", "kitty")
end)

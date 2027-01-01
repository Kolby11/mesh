local test = require("mesh.test")

local function output(name, x, logical_width, logical_height)
    return { name = name, description = name, width = logical_width * 2, height = logical_height * 2,
        logical_width = logical_width, logical_height = logical_height, refresh = 60.0, scale = 2.0, transform = 0,
        x = x, y = 0, focused = x == 0, vrr = false, hdr = false, disabled = false, modes = {} }
end

local function window(id, app, title, workspace, order, rect, floating)
    local entry = { id = id, app = app, title = title, workspace = workspace, focus_order = order, focused = order == 0 }
    if rect then
        entry.x, entry.y, entry.width, entry.height = rect[1], rect[2], rect[3], rect[4]
        entry.floating = floating == true
    end
    return entry
end

local function app(id, name)
    return { id = id, name = name, icon = "", pinned = false, running = true, focused = false, windows = 1 }
end

local TILED = {
    window("0xa", "kitty", "~/src", 1, 0, { 0, 0, 720, 900 }),
    window("0xb", "firefox", "MESH docs", 1, 1, { 720, 0, 720, 900 }),
    window("0xc", "mpv", "", 2, 2, { 360, 225, 720, 450 }, true),
}

local function desktop(h, windows, options)
    options = options or {}
    local services = {
        ["mesh.capture"] = { active = false, phase = "idle" },
        ["mesh.wm"] = {
            active_workspace = 1,
            active_window = { title = "~/src", class = "kitty" },
            workspaces = {
                { id = 1, name = "1", windows = 2, output = "DP-1" },
                { id = 2, name = "2", windows = 1, output = "DP-1" },
            },
            windows = windows,
        },
        ["mesh.apps"] = { apps = { app("kitty", "Kitty"), app("org.mozilla.firefox", "Firefox") } },
        ["mesh.display"] = { outputs = options.outputs or { output("DP-1", 0, 1440, 900) } },
    }
    if options.no_display then services["mesh.display"] = nil end
    local ui = h.mount({ width = 1440, output = { width = 1440, height = 900 }, services = services,
        settings = options.settings })
    h.advance(600)
    ui:find({ class = "st-workspaces" }):click()
    h.advance(900)
    return ui
end

-- The island also sets compositor glass through `mesh.wm`.
local function last_focus(ui)
    local found = nil
    for _, call in ui:calls("mesh.wm") do
        if call.method == "focus_window" or call.method == "focus_workspace" then found = call end
    end
    return found
end

-- A drawn window's rectangle within its card's stage.
local function placed(ui, card, name)
    local stage = ui:all({ class = "ws-stage" })[card].rect
    local rect = ui:find({ class = "ws-win", name = name }).rect
    return { rect.x - stage.x, rect.y - stage.y, rect.width, rect.height }
end

test("a workspace card draws each window where it is on the output", function(h)
    local ui = desktop(h, TILED)
    local cards = ui:all({ class = "ws-card" })
    h.expect(cards).count(8)
    h.expect(cards[4].rect.y).equals(cards[1].rect.y)
    h.expect(cards[5].rect.y).above(cards[1].rect.y + 100)
    local view = ui:find({ class = "ws-scroll" }).rect
    h.expect(cards[8].rect.y + cards[8].rect.height).below(view.y + view.height + 0.5)
    h.expect(ui:all({ class = "ws-win" })).count(3)
    h.expect(placed(ui, 1, "Switch to ~/src (Kitty)")).equals({ 0, 0, 99, 124 })
    h.expect(placed(ui, 1, "Switch to MESH docs (Firefox)")).equals({ 100, 0, 99, 124 })
    h.expect(placed(ui, 2, "Switch to mpv")).equals({ 50, 31, 99, 62 })

    local titles = {}
    for index, title in ipairs(ui:all({ class = "ws-win-title", hidden = true })) do titles[index] = title.attrs.content end
    h.expect(titles).contains("~/src").contains("MESH docs").contains("mpv")
    h.expect(ui:find({ class = "ws-win-focused" }).name).equals("Switch to ~/src (Kitty)")
    h.expect(ui:find({ class = "ws-win-floating" }).name).equals("Switch to mpv")
    h.expect(ui:find({ class = "ws-card-head", name = "Workspace 1, 2 windows" }).pressed).equals(true)
    h.expect(ui:find({ class = "ws-card-head", name = "Workspace 3, Empty" }).pressed).equals(false)
    h.expect(ui:diagnostics()).count(0)
end)

test("the miniature follows windows as they move, open and close", function(h)
    local ui = desktop(h, TILED)
    h.service("mesh.wm", { windows = {
        window("0xb", "firefox", "MESH docs", 1, 0, { 0, 0, 1440, 900 }),
        window("0xc", "mpv", "", 1, 1, { 1080, 450, 360, 225 }, true),
        window("0xd", "kitty", "logs", 2, 2, { 0, 0, 1440, 900 }),
    } })
    h.advance(100)
    h.expect(ui:all({ class = "ws-win" })).count(3)
    h.expect(placed(ui, 1, "Switch to MESH docs (Firefox)")).equals({ 0, 0, 199, 124 })
    h.expect(placed(ui, 1, "Switch to mpv")).equals({ 150, 63, 49, 30 })
    h.expect(placed(ui, 2, "Switch to logs (Kitty)")).equals({ 0, 0, 199, 124 })
    h.expect(ui:all({ name = "Switch to ~/src (Kitty)" })).count(0)
    -- The floating window is drawn above the tiled one it covers.
    local drawn = ui:all({ class = "ws-win" })
    h.expect({ drawn[1].name, drawn[2].name }).equals({ "Switch to MESH docs (Firefox)", "Switch to mpv" })
end)

test("clicking a drawn window focuses it and closes the panel", function(h)
    local ui = desktop(h, TILED)
    ui:find({ class = "ws-win", name = "Switch to MESH docs (Firefox)" }):click()
    h.advance(700)
    local last = last_focus(ui)
    -- Without `service.wm.control` for windows the shell refuses the call and
    -- the window's workspace is focused instead.
    if last.method == "focus_window" then
        h.expect({ last.args, last.status }).equals({ { id = "0xb" }, "completed" })
    else
        h.expect({ last.method, last.args }).equals({ "focus_workspace", { id = 1 } })
    end
    h.expect(ui:all({ class = "ws-workspaces" })).count(0)
end)

test("clicking the empty part of a miniature opens that workspace", function(h)
    local ui = desktop(h, TILED)
    local stage = ui:all({ class = "ws-stage" })[2].rect
    ui:tap(stage.x + 6, stage.y + 6)
    h.advance(700)
    h.expect(last_focus(ui)).equals({ interface = "mesh.wm", method = "focus_workspace", args = { id = 2 }, status = "completed" })
end)

test("an output of another shape is letterboxed, and each workspace uses its own output", function(h)
    local ui = desktop(h, {
        window("0xa", "kitty", "~/src", 1, 0, { 0, 0, 1440, 900 }),
        window("0xb", "firefox", "MESH docs", 2, 1, { 1440, 0, 1080, 1920 }),
    }, { outputs = { output("DP-1", 0, 1440, 900), output("DP-2", 1440, 1080, 1920) } })
    h.service("mesh.wm", { workspaces = {
        { id = 1, name = "1", windows = 1, output = "DP-1" },
        { id = 2, name = "2", windows = 1, output = "DP-2" },
    } })
    h.advance(100)
    h.expect(placed(ui, 1, "Switch to ~/src (Kitty)")).equals({ 0, 0, 199, 124 })
    h.expect(placed(ui, 2, "Switch to MESH docs (Firefox)")).equals({ 65, 0, 69, 124 })
end)

test("without output sizes the windows' own extent is the miniature", function(h)
    local ui = desktop(h, TILED, { no_display = true })
    h.expect(placed(ui, 1, "Switch to ~/src (Kitty)")).equals({ 0, 0, 99, 124 })
    h.expect(placed(ui, 1, "Switch to MESH docs (Firefox)")).equals({ 100, 0, 99, 124 })
end)

test("windows without geometry are listed as icons that still focus them", function(h)
    local ui = desktop(h, {
        window("0xa", "kitty", "~/src", 1, 0),
        window("0xb", "firefox", "MESH docs", 1, 1),
    })
    h.expect(ui:all({ class = "ws-win" })).count(0)
    h.expect(ui:all({ class = "ws-chip" })).count(2)
    ui:find({ class = "ws-chip", name = "Switch to ~/src (Kitty)" }):click()
    h.advance(700)
    h.expect(last_focus(ui).args).equals({ id = "0xa" })
    h.expect(ui:all({ class = "ws-workspaces" })).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("a provider without a window list keeps the window counts", function(h)
    local ui = desktop(h, nil)
    h.expect(ui:all({ class = "ws-win" })).count(0)
    h.expect(ui:all({ class = "ws-chip" })).count(0)
    h.expect(ui:all({ class = "ws-dot", hidden = true })).count(3)
    h.expect(ui:find({ class = "ws-card-head", name = "Workspace 1, 2 windows" })).exists()
    h.expect(ui:diagnostics()).count(0)
end)

test("the workspace previews are named in Slovak", function(h)
    local ui = desktop(h, TILED, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:find({ class = "ws-win", name = "Prepnúť na ~/src (Kitty)" })).exists()
    h.expect(ui:find({ class = "ws-win", name = "Prepnúť na mpv" })).exists()
    h.expect(ui:find({ class = "ws-card-head", name = "Plocha 1, 2 okná" })).exists()
    h.expect(ui:find({ class = "ws-card-head", name = "Plocha 3, Prázdna" })).exists()
end)

test("a window preview starts only on request and closes with Workspaces", function(h)
    local ui = desktop(h, TILED)
    h.expect(ui:calls("mesh.capture")).count(0)
    h.reply("mesh.capture", "start", { ok = true })
    ui:find({ class = "ws-preview-toggle" }):click()
    h.advance(100)
    h.expect(ui:calls("mesh.capture")[1].method).equals("start")
    h.service("mesh.capture", { active = true, phase = "selecting", owner = "@island/dynamic-island" })
    h.advance(700)
    h.expect(ui:text()).contains("Choose a window in the system picker.")
    h.expect(ui:find({ class = "island" }).rect.height).below(48)
    h.expect(ui:all({ class = "ws-card" })).count(0)
    h.expect(ui:all({ class = "ws-preview-frame" })).count(0)
    ui:find({ role = "button", name = "Close the panel" }):click()
    h.advance(600)
    h.expect(ui:calls("mesh.capture")).count(2)
    h.expect(ui:calls("mesh.capture")[2].method).equals("stop")
end)

test("a window preview never stops another caller's session", function(h)
    local ui = desktop(h, TILED)
    h.service("mesh.capture", { active = true, phase = "streaming", owner = "@demo/other" })
    h.advance(100)
    ui:find({ class = "ws-preview-toggle" }):click()
    h.advance(100)
    h.expect(ui:text()).contains("A window preview is already open. Stop it before starting another.")
    h.expect(ui:all({ class = "ws-preview-frame" })).count(0)
    ui:find({ class = "ws-preview-toggle" }):click()
    h.advance(100)
    h.expect(ui:all({ class = "ws-card" })).count(8)
    h.expect(ui:calls("mesh.capture")).count(0)
end)

test("a cancelled window preview restores the grid without restarting", function(h)
    local ui = desktop(h, TILED)
    h.reply("mesh.capture", "start", { ok = true })
    ui:find({ class = "ws-preview-toggle" }):click()
    h.advance(100)
    h.service("mesh.capture", { active = true, phase = "selecting", owner = "@island/dynamic-island" })
    h.advance(100)
    h.service("mesh.capture", { active = false, phase = "failed", error = "cancelled" })
    h.advance(100)
    h.expect(ui:text()).contains("No window selected.")
    ui:find({ class = "ws-preview-toggle" }):click()
    h.advance(100)
    h.expect(ui:all({ class = "ws-card" })).count(8)
    h.expect(ui:calls("mesh.capture")).count(1)
end)

test("a window preview explains a refused gesture without requesting a monitor", function(h)
    local ui = desktop(h, TILED)
    h.reply("mesh.capture", "start", { ok = false, error = "user_gesture_required" })
    ui:find({ class = "ws-preview-toggle" }):click()
    h.advance(100)
    h.expect(ui:text()).contains("Press Preview window again to open the system picker.")
    h.expect(ui:calls("mesh.capture")).count(1)
    h.expect(ui:all({ class = "ws-preview-frame" })).count(0)
end)

local test = require("mesh.test")

local function wm(window)
    return { services = { ["mesh.wm"] = { active_window = window, workspaces = {} } } }
end

-- Mounted alone, the widget is narrower than its 720px container rule and is
-- not displayed, so the title is read from the text element's content.
local function title(ui)
    return ui:find({ class = "wt-text", hidden = true }).attrs.content
end

test("shows the focused window's title", function(h)
    local ui = h.mount(wm({ title = "README.md - Visual Studio Code", app_id = "code" }))
    h.expect(title(ui)).equals("README.md - Visual Studio Code")
    h.expect(ui:diagnostics()).count(0)
end)

test("follows focus changes", function(h)
    local ui = h.mount(wm({ title = "Terminal" }))
    h.service("mesh.wm", { active_window = { title = "Firefox" } })
    h.expect(title(ui)).equals("Firefox")
end)

test("with no focused window it reads Desktop", function(h)
    local ui = h.mount(wm(nil))
    h.expect(title(ui)).equals("Desktop")
end)

test("a window with an empty or missing title reads Desktop", function(h)
    local ui = h.mount(wm({ title = "" }))
    h.expect(title(ui)).equals("Desktop")
    h.service("mesh.wm", { active_window = { app_id = "steam" } })
    h.expect(title(ui)).equals("Desktop")
end)

test("without a window manager it reads Desktop", function(h)
    local ui = h.mount()
    h.expect(title(ui)).equals("Desktop")
end)

test("a long title is cut to 35 characters ending in an ellipsis", function(h)
    local long = string.rep("abcdefghij", 5)
    local ui = h.mount(wm({ title = long }))
    local shown = title(ui)
    h.expect(utf8.len(shown)).equals(35)
    h.expect(shown).equals(string.sub(long, 1, 34) .. "…")
end)

test("a title of exactly 36 characters is not cut", function(h)
    local exact = string.rep("x", 36)
    local ui = h.mount(wm({ title = exact }))
    h.expect(title(ui)).equals(exact)
end)

test("a long multibyte title is cut on a character boundary", function(h)
    local long = string.rep("ž", 40)
    local ui = h.mount(wm({ title = long }))
    local shown = title(ui)
    h.expect(utf8.len(shown)).equals(35)
    h.expect(shown).equals(string.rep("ž", 34) .. "…")
end)

test("a title change repaints without rebuilding the widget", function(h)
    local ui = h.mount(wm({ title = "Terminal" }))
    local name = "Terminal"
    local m = ui:measure("title change", function()
        name = if name == "Terminal" then "Firefox" else "Terminal"
        h.service("mesh.wm", { active_window = { title = name } })
    end)
    h.expect(m.stages_ms.tree_build).equals(nil)
end)

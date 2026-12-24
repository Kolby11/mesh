local test = require("mesh.test")

local FIREFOX_ICON = "/usr/share/icons/hicolor/scalable/apps/firefox.svg"

local function app(id, name, fields)
    local entry = { id = id, name = name, icon = "", pinned = true, running = false, focused = false, windows = 0 }
    for key, value in fields or {} do
        entry[key] = value
    end
    return entry
end

local function tiles(ui)
    local names = {}
    for _, el in ui:all({ role = "button" }) do
        if el.classes[1] == "tile" and not table.find(el.classes, "glyph-tile") then
            names[#names + 1] = el.name
        end
    end
    return names
end

test("pinned and running apps are named tiles with their state", function(h)
    local ui = h.mount({
        services = {
            ["mesh.apps"] = {
                apps = {
                    app("firefox", "Firefox", { icon = FIREFOX_ICON, running = true, focused = true, windows = 2 }),
                    app("org.gnome.Nautilus", "Files"),
                    app("kitty", "kitty", { pinned = false, running = true, windows = 1 }),
                },
            },
        },
    })
    h.expect(tiles(ui)).equals({ "Firefox", "Files", "kitty" })
    h.expect(ui:find({ ref = "firefox" }).classes).contains("tile-focused")
    h.expect(ui:find({ ref = "kitty" }).classes).lacks("tile-focused")
    h.expect(#ui:all({ class = "dot-running" })).equals(2)
    -- A file icon shows the artwork; an app without one gets the generic glyph.
    h.expect(ui:find({ ref = "firefox" }).attrs.title).equals("Firefox")
    local images = ui:all({ class = "app-icon", tag = "image", hidden = true })
    local glyphs = ui:all({ class = "app-glyph", hidden = true })
    h.expect(images[1].attrs.src).equals(FIREFOX_ICON)
    h.expect({ images[1].visible, glyphs[1].visible }).equals({ true, false })
    h.expect({ images[2].visible, glyphs[2].visible }).equals({ false, true })
end)

test("clicking a tile activates that app", function(h)
    local ui = h.mount({
        services = { ["mesh.apps"] = { apps = { app("firefox", "Firefox"), app("kitty", "kitty", { running = true }) } } },
    })
    ui:find({ ref = "kitty" }):click()
    ui:find({ ref = "firefox" }):press("Enter")
    local calls = ui:calls("mesh.apps")
    h.expect(calls).count(2)
    h.expect({ calls[1].method, calls[1].args, calls[1].status }).equals({ "activate", { id = "kitty" }, "completed" })
    h.expect(calls[2].args).equals({ id = "firefox" })
    h.expect(ui:diagnostics()).count(0)
end)

test("without an apps provider only the launchers remain", function(h)
    local ui = h.mount()
    h.expect(tiles(ui)).count(0)
    h.expect(ui:find({ role = "button", name = "Applications" })).exists()
    h.expect(ui:find({ role = "button", name = "App grid" })).exists()
    ui:find({ role = "button", name = "App grid" }):click()
    h.expect(ui:calls()).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("the divider separates apps from the launchers and leaves with the last app", function(h)
    for _, layout in { "shelf", "floating" } do
        local ui = h.mount({ props = { desktop_layout = layout }, services = { ["mesh.apps"] = { apps = {} } } })
        h.expect(ui:query({ class = "dock-divider" })).missing()
        h.service("mesh.apps", { apps = { app("kitty", "kitty") } })
        h.expect(ui:query({ class = "dock-divider" })).exists()
        h.service("mesh.apps", { apps = {} })
        h.expect(ui:query({ class = "dock-divider" })).missing()
    end
end)

test("the midnight tone keeps the dock dark under a light theme", function(h)
    local ui = h.mount({ width = 420, props = { tone = "midnight", show_search = false }, theme = "@mesh/meadow" })
    h.advance(600)
    ui:expect_image("tests/images/midnight-meadow.png")
    h.expect(ui:diagnostics()).count(0)
end)

test("Glass keeps settings and shell switching when search is hidden", function(h)
    local ui = h.mount({ props = { show_search = false } })
    h.expect(ui:query({ ref = "glassLauncher" })).missing()
    h.expect(ui:find({ role = "button", name = "Settings" })).exists()
    h.expect(ui:find({ role = "button", name = "Switch preset" })).exists()
    ui:find({ role = "button", name = "App grid" }):click()
    h.expect(ui:diagnostics()).count(0)
end)

test("a long list of apps all get tiles, and closed apps leave", function(h)
    local list = {}
    for index = 1, 24 do
        list[index] = app("app" .. index, "App " .. index, { running = index % 2 == 0 })
    end
    local ui = h.mount({ services = { ["mesh.apps"] = { apps = list } } })
    h.expect(tiles(ui)).count(24)
    h.expect(#ui:all({ class = "dot-running" })).equals(12)

    table.remove(list, 5)
    h.service("mesh.apps", { apps = list })
    h.expect(tiles(ui)).count(23)
    h.expect(ui:query({ ref = "app5" })).missing()
    h.expect(ui:query({ ref = "app6" })).exists()
end)

test("a focus change restyles without rebuilding the dock", function(h)
    local ui = h.mount({
        services = { ["mesh.apps"] = { apps = { app("firefox", "Firefox", { running = true }), app("kitty", "kitty") } } },
    })
    h.advance(600) -- past the dock's entrance animation
    local focused = false
    local m = ui:measure("focus change", function()
        focused = not focused
        h.service("mesh.apps", { apps = { app("firefox", "Firefox", { running = true, focused = focused }), app("kitty", "kitty") } })
    end)
    h.expect(m.frames.max).equals(1)
    h.expect(m.stages_ms.tree_build).equals(nil)
end)

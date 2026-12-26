local test = require("mesh.test")

-- The launcher is a popover anchored to its host's `glassLauncher` button, so
-- alone it stays closed; its contents are still built and answer to actions.
-- Opening and closing it is covered by its hosts' tests.
local function app(id, name, running, pinned)
    return { id = id, name = name, icon = "", running = running, pinned = pinned, windows = running and 1 or 0, focused = false }
end

local function mount(h, settings)
    return h.mount({
        settings = settings,
        services = { ["mesh.apps"] = { installed = {
            app("files", "Files", true, false),
            app("terminal", "Terminal", false, true),
            app("text", "Text Editor", false, false),
        } } },
    })
end

local function names(ui)
    local list = {}
    for _, item in ui:all({ role = "menu-item", hidden = true }) do list[#list + 1] = item.attrs["aria-label"] end
    return list
end

local function search(h, ui, text)
    ui:find({ ref = "search", hidden = true }):type(text)
    h.advance(50)
end

test("typing filters by name and Enter launches the first match once", function(h)
    local ui = mount(h)
    h.expect(names(ui)).equals({ "Files", "Terminal", "Text Editor" })
    search(h, ui, "TE")
    h.expect(names(ui)).equals({ "Terminal", "Text Editor" })
    ui:press("Enter")
    h.advance(50)
    local calls = ui:calls("mesh.apps")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("activate")
    h.expect(calls[1].status).equals("completed")
    h.expect(ui:diagnostics()).count(0)
end)

test("the list view names each application's state and marks its button", function(h)
    local ui = mount(h)
    local function view(name) return ui:find({ role = "button", name = name, hidden = true }) end
    h.expect(view("Grid view").pressed).truthy()
    view("List view"):click()
    h.advance(50)
    h.expect(view("List view").pressed).truthy()
    h.expect(view("Grid view").pressed).falsy()
    local states = {}
    for _, node in ui:all({ class = "app-status", hidden = true }) do states[#states + 1] = node.attrs.content end
    h.expect(states).equals({ "Running", "Pinned application", "Installed" })
end)

test("no match says so, in Slovak too", function(h)
    local ui = mount(h, { shell = { i18n = { locale = "sk" } } })
    search(h, ui, "zzz")
    h.expect(names(ui)).count(0)
    h.expect(ui:find({ class = "empty", hidden = true }).attrs.content).differs("No matching applications")
    h.expect(ui:diagnostics()).count(0)
end)

for edge, side in { top = "bottom", bottom = "top", right = "left", left = "right" } do
    test("launcher opens inward from " .. edge .. " and keeps the configured gap", function(h)
        local ui = h.mount({
            props = { gap = 17 },
            settings = { ["@mesh/app-launcher#test"] = { surface = { anchor = edge } } },
        })
        local popup = ui:find({ class = "launcher-shell", hidden = true }).attrs
        h.expect(popup.anchor).equals(side)
        h.expect(popup.gravity).equals(side)
        h.expect(tonumber(popup["offset-x"])).equals(edge == "left" and 17 or edge == "right" and -17 or 0)
        h.expect(tonumber(popup["offset-y"])).equals(edge == "top" and 17 or edge == "bottom" and -17 or 0)
    end)
end

test("an explicit launcher side stays in effect on a mirrored host", function(h)
    local ui = h.mount({
        props = { side = "bottom" },
        settings = { ["@mesh/app-launcher#test"] = { surface = { anchor = "left" } } },
    })
    local popup = ui:find({ class = "launcher-shell", hidden = true }).attrs
    h.expect(popup.anchor).equals("bottom")
    h.expect(popup.gravity).equals("bottom")
end)

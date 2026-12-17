local test = require("mesh.test")

local function workspaces(active, list)
    return { services = { ["mesh.wm"] = { active_workspace = active, workspaces = list } } }
end

local THREE = {
    { id = 1, name = "", windows = 2 },
    { id = 2, name = "web", windows = 1 },
    { id = 5, name = "", windows = 0 },
}

-- Mounted alone, the strip is narrower than its 560px container rule and is
-- not displayed. Queries include hidden elements, and labels are read from
-- the authored `aria-label` because hidden elements project no name.
local function buttons(ui)
    return ui:all({ class = "ws-btn", hidden = true })
end

local function labels(ui)
    local found = {}
    for _, element in buttons(ui) do
        found[#found + 1] = element.attrs["aria-label"]
    end
    return found
end

local function button(ui, label)
    for _, element in buttons(ui) do
        if element.attrs["aria-label"] == label then
            return element
        end
    end
    error(`no workspace button labelled {label}`, 2)
end

test("one named button per workspace, falling back to the id", function(h)
    local ui = h.mount(workspaces(1, THREE))
    h.expect(labels(ui)).equals({ "1", "web", "5" })
    h.expect(button(ui, "web").role).equals("button")
    h.expect(button(ui, "web").attrs.title).equals("web")
    h.expect(ui:diagnostics()).count(0)
end)

test("the active workspace's button is marked active", function(h)
    local ui = h.mount(workspaces(2, THREE))
    h.expect(button(ui, "web").classes).contains("ws-btn-active")
    h.expect(button(ui, "1").classes).lacks("ws-btn-active")
    h.service("mesh.wm", { active_workspace = 5 })
    h.expect(button(ui, "5").classes).contains("ws-btn-active")
    h.expect(button(ui, "web").classes).lacks("ws-btn-active")
end)

test("a new workspace appears and a removed one disappears", function(h)
    local ui = h.mount(workspaces(1, THREE))
    h.service("mesh.wm", { workspaces = { THREE[1], { id = 7, name = "chat", windows = 1 } } })
    h.expect(labels(ui)).equals({ "1", "chat" })
end)

local function indicator(ui)
    return ui:find({ class = "ws-active-indicator", hidden = true }).attrs
end

test("the indicator slides under the active workspace's slot", function(h)
    local ui = h.mount(workspaces(1, THREE))
    h.expect(indicator(ui).hidden).equals("false")
    h.expect(indicator(ui).style).contains("translateX(0px)")
    h.service("mesh.wm", { active_workspace = 5 })
    h.expect(indicator(ui).style).contains("translateX(52px)")
end)

test("an active workspace missing from the list hides the indicator", function(h)
    local ui = h.mount(workspaces(9, THREE))
    h.expect(indicator(ui).hidden).equals("true")
    h.expect(ui:query({ class = "ws-btn-active", hidden = true })).missing()
end)

test("no workspaces or no window manager shows no buttons and no indicator", function(h)
    local ui = h.mount(workspaces(1, {}))
    h.expect(buttons(ui)).count(0)
    h.expect(indicator(ui).hidden).equals("true")
    local bare = h.mount()
    h.expect(buttons(bare)).count(0)
    h.expect(indicator(bare).hidden).equals("true")
end)

test("switching the active workspace does not rebuild the strip", function(h)
    local ui = h.mount(workspaces(1, THREE))
    local active = 1
    local m = ui:measure("switch", function()
        active = if active == 1 then 2 else 1
        h.service("mesh.wm", { active_workspace = active })
    end)
    h.expect(m.stages_ms.tree_build).equals(nil)
end)

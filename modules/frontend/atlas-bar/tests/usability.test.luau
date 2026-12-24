local test = require("mesh.test")

test("the clock follows the 12-hour setting", function(h)
    local ui = h.mount({ width = 1366, settings = { shell = { i18n = { hour_cycle = "h12" } } } })
    local text = table.concat(ui:text(), " ")
    h.expect(string.find(text, "%d:%d%d.-[AP]M") ~= nil).equals(true)
end)

test("the layout button is announced by name", function(h)
    local ui = h.mount({ width = 1366, props = { variant = "eidos" } })
    h.expect(ui:query({ role = "button", name = "Change layout" })).exists()
end)

test("workspace marks name their workspace and rest without a window manager", function(h)
    local services = { ["mesh.wm"] = { active_workspace = 1, workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 0 } } } }
    for _, variant in { "eidos", "cyberpunk", "bnsplit" } do
        local ui = h.mount({ width = 1366, props = { variant = variant }, services = services })
        h.expect(ui:find({ role = "button", name = "Workspace 2" }).disabled).equals(false)
        local bare = h.mount({ width = 1366, props = { variant = variant } })
        h.expect(bare:find({ role = "button", name = "Workspace 2" }).disabled).equals(true)
    end
end)

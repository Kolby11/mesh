local test = require("mesh.test")

local function wm(last)
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 1 }, { id = last or 3, name = "", windows = 1 } },
        },
    }
end

test("a shelf cup is announced as its workspace", function(h)
    local ui = h.mount({ props = { view = "shelf" }, services = wm() })
    h.expect(ui:query({ role = "button", name = "Workspace 2" })).exists()
end)

local test = require("mesh.test")

local function wm(last)
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 1 }, { id = last or 3, name = "", windows = 1 } },
        },
    }
end

test("signals are announced in full and not by their abbreviation", function(h)
    local ui = h.mount({ width = 1366, props = { view = "line" }, services = wm() })
    h.expect(ui:query({ role = "button", name = "SND" })).missing()
    h.expect(ui:query({ role = "button", name = "Settings" })).exists()
end)

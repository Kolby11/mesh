local test = require("mesh.test")

local function wm(last)
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 1 }, { id = last or 3, name = "", windows = 1 } },
        },
    }
end

test("a page number is announced as its workspace", function(h)
    local ui = h.mount({ width = 1366, services = wm() })
    h.expect(ui:query({ role = "button", name = "Page 2" })).exists()
end)

test("the volume note is disabled without an audio service", function(h)
    local ui = h.mount({ width = 1366 })
    h.expect(ui:find({ role = "button", name = "VOLUME UNAVAILABLE" }).disabled).equals(true)
    local live = h.mount({ width = 1366, services = { ["mesh.audio"] = { percent = 40, muted = false } } })
    h.expect(live:find({ role = "button", name = "VOLUME 40%" }).disabled).equals(false)
end)

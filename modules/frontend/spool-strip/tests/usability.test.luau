local test = require("mesh.test")

local function wm(last)
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 1 }, { id = last or 3, name = "", windows = 1 } },
        },
    }
end

test("a frame is announced as its workspace", function(h)
    local ui = h.mount({ width = 1920, services = wm() })
    h.expect(ui:query({ role = "button", name = "Workspace 2" })).exists()
end)

test("nine workspaces leave every control on a laptop display", function(h)
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 }, services = wm(9) })
    h.advance(1000)
    h.expect(ui:all({ class = "strip-frame" })).count(9)
    for _, button in ui:all({ tag = "button" }) do
        h.expect(button.rect.x + button.rect.width).below(1367)
        h.expect(button.rect.width).above(20)
    end
end)

test("a long track title stays in its own column", function(h)
    local services = wm()
    services["mesh.media"] = { title = string.rep("Overture", 12), artist = string.rep("Orchestra", 12), player = "mpv", playback_state = "playing", position = 1, length = 9 }
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 }, services = services })
    h.advance(1000)
    local column = ui:find({ class = "strip-showing" }).rect
    h.expect(ui:find({ class = "strip-showing-title" }).rect.x).above(column.x - 1)
    h.expect(ui:find({ class = "strip-showing-artist" }).rect.x).above(column.x - 1)
end)

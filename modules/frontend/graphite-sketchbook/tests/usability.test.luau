local test = require("mesh.test")

local function wm(last)
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 1 }, { id = last or 3, name = "", windows = 1 } },
        },
    }
end

test("a margin page is announced as its workspace", function(h)
    local ui = h.mount({ props = { part = "margin" }, services = wm() })
    h.expect(ui:query({ role = "button", name = "Page 2" })).exists()
end)

test("nine pages leave the margin's controls on a laptop display", function(h)
    local ui = h.mount({ props = { part = "margin" }, output = { width = 1366, height = 768 }, services = wm(9) })
    h.advance(500)
    h.expect(ui:all({ class = "gm-page" })).count(9)
    for _, button in ui:all({ tag = "button" }) do
        h.expect(button.rect.y + button.rect.height).below(769)
        h.expect(button.rect.x + button.rect.width).below(105)
    end
end)

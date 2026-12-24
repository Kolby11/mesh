local test = require("mesh.test")

local function wm(last)
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 1 }, { id = last or 3, name = "", windows = 1 } },
        },
    }
end

test("decks name their workspace and rest without a window manager", function(h)
    local ui = h.mount({ services = wm() })
    h.expect(ui:find({ role = "button", name = "Workspace 2, 1 windows" }).disabled).equals(false)
    local bare = h.mount({})
    local deck = bare:find({ role = "button", name = "Workspace 1, 0 windows" })
    h.expect(deck.disabled).equals(true)
    h.expect(deck.attrs["aria-pressed"]).equals("false")
end)

test("transport keys are announced by name", function(h)
    local ui = h.mount({})
    h.expect(ui:query({ role = "button", name = "Previous track" })).exists()
end)

test("the alert count stays on the card in Slovak", function(h)
    local ui = h.mount({ width = 128, output = { width = 1366, height = 768 }, settings = { shell = { i18n = { locale = "sk" } } } })
    local card = ui:find({ class = "comms" }).rect
    local count = ui:find({ class = "count", hidden = true }).rect
    h.expect(count.x + count.width).below(card.x + card.width)
end)

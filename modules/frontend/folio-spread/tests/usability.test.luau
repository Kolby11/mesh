local test = require("mesh.test")
local LONG = "Najneobhospodarovávateľnejšia aplikácia s veľmi dlhým názvom pre testovanie"
local function app(id, name, running)
    return { id = id, name = name, icon = "", pinned = false, running = running == true, focused = false, windows = 0 }
end

test("a long letter is shortened between characters", function(h)
    local ui = h.mount({ width = 1366, services = {
        ["mesh.notifications"] = { notifications = { {
            id = 1, app_name = "Mail", summary = "Správa", body = string.rep("č", 200), urgency = 1, actions = {}, time = 1,
        } } },
    } })
    h.advance(500)
    h.expect(ui:text()).contains(string.rep("č", 139) .. "…")
end)

test("a long application name keeps its page number on the sheet", function(h)
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 }, services = {
        ["mesh.apps"] = { apps = {}, installed = { app("long", LONG) } },
    } })
    h.advance(500)
    local entry = ui:find({ class = "folio-entry" }).rect
    local page = ui:find({ class = "folio-entry-page" }).rect
    h.expect(page.x + page.width).below(entry.x + entry.width + 1)
end)

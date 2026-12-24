local test = require("mesh.test")
local LONG = "Najneobhospodarovávateľnejšia aplikácia s veľmi dlhým názvom pre testovanie"
local function app(id, name, running)
    return { id = id, name = name, icon = "", pinned = false, running = running == true, focused = false, windows = 0 }
end

local function mount(h, installed, running)
    local ui = h.mount({ width = 1366, services = { ["mesh.apps"] = { apps = running or {}, installed = installed } } })
    h.advance(1000)
    return ui
end

test("a long application name stays on the page", function(h)
    local ui = mount(h, {}, { app("long", LONG, true) })
    for _, node in ui:all({ tag = "button" }) do
        h.expect(node.rect.x + node.rect.width).below(1367)
    end
end)

test("the launcher ignores case outside ASCII", function(h)
    local ui = mount(h, { app("reader", "Čítačka"), app("files", "Files") })
    ui:find({ ref = "prose_open" }):click()
    h.advance(100)
    ui:find({ ref = "prose_ask" }):type("čít")
    h.advance(300)
    h.expect(ui:text()).contains("Čítačka")
end)

test("a note opened from the keyboard hands focus to its links", function(h)
    local ui = h.mount({ width = 1366, services = { ["mesh.audio"] = { percent = 40, muted = false } } })
    h.advance(1000)
    ui:find({ ref = "prose_volume" }):focus()
    ui:press("Enter")
    h.advance(500)
    local first
    for _, node in ui:all({ class = "prose-link" }) do
        if node.focused then first = node.name end
    end
    h.expect(first).equals("quiet")
    ui:press("Enter")
    h.expect(ui:calls("mesh.audio")).count(1)
end)

test("a link in an open note answers a scripted click", function(h)
    local ui = h.mount({ width = 1366, services = { ["mesh.audio"] = { percent = 40, muted = false } } })
    h.advance(1000)
    ui:find({ ref = "prose_volume" }):tap()
    h.advance(500)
    ui:find({ class = "prose-link", name = "loud" }):click()
    h.expect(ui:calls("mesh.audio")).count(1)
end)

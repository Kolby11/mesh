local test = require("mesh.test")

local SESSION = { services = { ["mesh.session"] = { available = true } } }

local function methods(ui)
    local names = {}
    for _, call in ipairs(ui:calls("mesh.session")) do
        names[#names + 1] = call.method
    end
    return names
end

test("the three actions are named buttons", function(h)
    local ui = h.mount(SESSION)
    for _, name in ipairs({ "Sleep", "Restart", "Power off" }) do
        local button = ui:find({ role = "button", name = name })
        h.expect(button.disabled).falsy()
        h.expect(button.attrs.title).equals(name)
    end
    h.expect(ui:diagnostics()).count(0)
end)

test("Sleep suspends at once", function(h)
    local ui = h.mount(SESSION)
    ui:find("Sleep"):click()
    h.expect(methods(ui)).equals({ "suspend" })
    h.expect(ui:calls("mesh.session")[1].status).equals("completed")
end)

test("Restart takes a second click to confirm", function(h)
    local ui = h.mount(SESSION)
    ui:find("Restart"):click()
    h.expect(ui:calls()).count(0)
    local armed = ui:find("Click again to restart")
    h.expect(armed.classes).contains("action-armed")
    armed:click()
    h.expect(methods(ui)).equals({ "reboot" })
    h.expect(ui:query("Restart")).exists()
end)

test("Power off takes a second click, and the arming lapses after three seconds", function(h)
    local ui = h.mount(SESSION)
    ui:find("Power off"):click()
    h.expect(ui:query("Click again to power off")).exists()
    h.advance(3100)
    h.expect(ui:query("Click again to power off")).missing()
    ui:find("Power off"):click()
    h.expect(ui:calls()).count(0)
    ui:find("Click again to power off"):click()
    h.expect(methods(ui)).equals({ "poweroff" })
end)

test("arming one action disarms the other, and Sleep disarms both", function(h)
    local ui = h.mount(SESSION)
    ui:find("Restart"):click()
    ui:find("Power off"):click()
    h.expect(ui:query("Restart")).exists()
    h.expect(ui:query("Click again to power off")).exists()
    -- A click on Restart now only arms it; the earlier arming was dropped.
    ui:find("Restart"):click()
    h.expect(ui:calls()).count(0)
    ui:find("Sleep"):click()
    h.expect(ui:query("Restart")).exists()
    h.expect(ui:query("Power off")).exists()
    h.expect(methods(ui)).equals({ "suspend" })
end)

test("without a session provider every action is disabled", function(h)
    local ui = h.mount()
    for _, name in ipairs({ "Sleep", "Restart", "Power off" }) do
        h.expect(ui:find({ role = "button", name = name }).disabled).truthy()
    end
    ui:find("Sleep"):click()
    ui:find("Restart"):click()
    ui:find("Restart"):click()
    h.expect(ui:calls()).count(0)
end)

test("the pointer reveals the panel and leaving slides it away", function(h)
    local ui = h.mount(SESSION)
    local edge = ui:find({ class = "edge" })
    h.expect(ui:find({ class = "panel" }).classes).lacks("panel-open")
    edge:hover()
    h.expect(ui:find({ class = "panel" }).classes).contains("panel-open")
    h.expect(ui:find({ class = "edge" }).classes).contains("edge-expanded")
    -- The pointer lands on what is drawn, so let the panel slide in first.
    h.advance(300)
    ui:find("Restart"):tap()
    h.expect(ui:find("Click again to restart").classes).contains("action-armed")
    ui:leave()
    h.expect(ui:find({ class = "panel" }).classes).lacks("panel-open")
    -- Leaving disarms a pending confirmation, and the edge narrows only
    -- once the slide has finished.
    h.expect(ui:find("Restart")).truthy()
    h.expect(ui:find({ class = "edge" }).classes).contains("edge-expanded")
    h.advance(250)
    h.expect(ui:find({ class = "edge" }).classes).lacks("edge-expanded")
    h.expect(ui:calls("mesh.session")).count(0)
end)

test("the actions dim without a session service", function(h)
    local ui = h.mount({})
    ui:find({ class = "edge" }):hover()
    h.advance(400)
    local idle = ui:find({ role = "button", name = "Sleep" })
    h.expect(idle.disabled).truthy()
    h.service("mesh.session", { available = true })
    h.advance(100)
    local live = ui:find({ role = "button", name = "Sleep" })
    h.expect(live.disabled).falsy()
    h.expect(idle.opacity).below(live.opacity)
end)

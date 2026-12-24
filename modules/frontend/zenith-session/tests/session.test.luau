local test = require("mesh.test")

test("the drawer offers suspend, restart and power off", function(h)
    local ui = h.mount({ services = { ["mesh.session"] = {} } })
    for _, name in { "Suspend", "Restart", "Power off", "Close" } do
        h.expect(ui:find({ role = "button", name = name }).disabled).falsy()
    end
    h.expect(ui:diagnostics()).count(0)
end)

test("each action hides the drawer and calls its session method", function(h)
    for name, method in { Suspend = "suspend", Restart = "reboot", ["Power off"] = "poweroff" } do
        local ui = h.mount({ services = { ["mesh.session"] = {} } })
        ui:find({ role = "button", name = name }):click()
        local calls = ui:calls("mesh.session")
        h.expect(calls).count(1)
        h.expect(calls[1].method).equals(method)
        h.expect(ui:surface_requests("hide")[1].surface).equals("@mesh/zenith-session")
    end
end)

test("the actions are disabled without a session service", function(h)
    local ui = h.mount({ services = { ["mesh.session"] = { available = false } } })
    h.expect(ui:find({ role = "button", name = "Suspend" }).disabled).truthy()
    h.service("mesh.session", { available = true })
    h.expect(ui:find({ role = "button", name = "Suspend" }).disabled).falsy()
end)

test("Close hides the drawer without calling the service", function(h)
    local ui = h.mount({ services = { ["mesh.session"] = {} } })
    ui:find({ role = "button", name = "Close" }):click()
    h.expect(ui:calls("mesh.session")).count(0)
    h.expect(ui:surface_requests("hide")[1].surface).equals("@mesh/zenith-session")
end)

test("the drawer mirrors itself for a dock on the right", function(h)
    local ui = h.mount({ services = { ["mesh.session"] = {} }, settings = { shell = { layout = { dock_side = "right" } } } })
    h.expect(ui:find({ class = "drawer" }).classes).contains("rail-right")
end)

test("the drawer reads in Slovak", function(h)
    local ui = h.mount({
        services = { ["mesh.session"] = {} },
        settings = { shell = { i18n = { locale = "sk" } } },
    })
    ui:find({ role = "button", name = "Reštartovať" }):click()
    h.expect(ui:calls("mesh.session")[1].method).equals("reboot")
    h.expect(ui:diagnostics()).count(0)
end)

local test = require("mesh.test")

local function apps(active)
    return {
        available = true,
        apps = {
            { id = "editor.desktop", name = "Editor", pinned = true, focused = active == "editor" },
            { id = "mail.desktop", name = "Mail", running = true, focused = active == "mail" },
        },
    }
end

test("the task ribbon activates a desktop id and tracks focus from the provider", function(h)
    local ui = h.mount({ services = { ["mesh.apps"] = apps("mail") } })
    h.expect(ui:find({ class = "current" }).name).equals("Mail")
    ui:find({ role = "button", name = "Editor" }):tap()
    local calls = ui:calls("mesh.apps")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("activate")
    h.expect(calls[1].args.id).equals("editor.desktop")
    h.expect(ui:find({ class = "current" }).name).equals("Mail")
    h.service("mesh.apps", apps("editor"))
    h.expect(ui:find({ class = "current" }).name).equals("Editor")
    h.expect(ui:find({ role = "button", name = "Mail" }).pressed).equals(false)
    h.expect(ui:diagnostics()).count(0)
end)

test("when the app provider disconnects stale tasks disappear until recovery", function(h)
    local ui = h.mount({ services = { ["mesh.apps"] = apps("mail") } })
    local stale = apps("mail")
    stale.available = false
    h.service("mesh.apps", stale)
    h.expect(ui:all({ class = "key" })).count(0)
    h.service("mesh.apps", apps("editor"))
    h.expect(ui:all({ class = "key" })).count(2)
    h.expect(ui:calls("mesh.apps")).count(0)
end)

test("narrow Slovak screens retain launcher and Settings actions beside the task rail", function(h)
    local ui = h.mount({
        width = 390,
        scale = 1.25,
        settings = { shell = { i18n = { locale = "sk" } } },
        services = { ["mesh.apps"] = apps("mail") },
    })
    h.expect(ui:query({ class = "apps-label" })).missing()
    local button = ui:find({ role = "button", name = "Otvoriť spúšťač aplikácií" })
    local settings = ui:find({ role = "button", name = "Nastavenia" })
    local profile = ui:find({ class = "profile" }).rect
    h.expect(profile.x + profile.width).below(391)
    h.expect(ui:find({ class = "task-scroll" }).rect.width).above(60)
    settings:tap()
    h.expect(ui:surface_requests("show")[1].surface).equals("@mesh/settings")
    button:tap()
    h.expect(#ui:popups()).above(0)
end)

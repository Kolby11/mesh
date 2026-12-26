local test = require("mesh.test")

test("lock previews default to a count and immediately forget opted-in titles when hidden", function(h)
    local ui = h.mount({ width = 1280, output = { width = 1280, height = 800 }, services = {
        ["mesh.notifications"] = { available = true, notifications = {
            { id = 1, app_name = "Mail", summary = "Hello", body = "Secret",
              image = "/secret.png", actions = { { key = "reply", label = "Respond" } } },
        } },
    } })
    h.advance(300)
    h.expect(ui:find({ class = "notifications-text" }).text).equals("1 notification")
    ui:find({ ref = "field" }):type("password")
    h.service("mesh.notifications", { lock_screen_content = "show" })
    h.advance(100)
    h.expect(ui:find({ class = "notifications-text" }).text).equals("1 notification · Hello")
    h.expect(ui:text()).lacks("Secret")
    h.expect(ui:text()).lacks("Respond")
    h.expect(ui:text()).lacks("password")
    h.service("mesh.notifications", { lock_screen_content = "hide" })
    h.advance(100)
    h.expect(ui:query({ class = "notifications-text", hidden = true })).missing()
    h.expect(ui:find({ ref = "field" }).visible).equals(true)
    h.expect(ui:calls("mesh.notifications")).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

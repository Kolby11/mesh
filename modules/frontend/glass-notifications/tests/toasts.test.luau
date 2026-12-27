local test = require("mesh.test")

local function note(id, fields)
    local n = {
        id = id,
        app_name = "Mail",
        app_icon = "mail-unread",
        image = "",
        summary = "Message " .. id,
        body = "",
        urgency = 1,
        actions = {},
        time = os.time(),
        popup = true,
    }
    for key, value in fields or {} do
        n[key] = value
    end
    return n
end

local function mount(h, notifications)
    return h.mount({ services = { ["mesh.notifications"] = { notifications = notifications } } })
end

test("a toast shows its sender, summary, body and actions", function(h)
    local ui = mount(h, {
        note(7, {
            body = "Lunch at noon?",
            actions = {
                { key = "default", label = "Open" },
                { key = "reply", label = "Reply" },
                { key = "archive", label = "Archive" },
            },
        }),
    })
    local text = ui:text()
    h.expect(text).contains("Mail").contains("Message 7").contains("Lunch at noon?").contains("Just now")
    -- The default action is the card itself, not a button of its own.
    local actions = ui:all({ class = "toast-action" })
    h.expect(#actions).equals(2)
    h.expect(actions[1].name).equals("Reply")
    h.expect(actions[2].name).equals("Archive")
    h.expect(ui:find({ class = "toast-close" }).name).equals("Dismiss notification")
    h.expect(ui:find({ class = "toast-copy" }).attrs["aria-label"]).equals("Message 7")
end)

test("buttons call the service with the toast's id", function(h)
    local ui = mount(h, {
        note(3, { actions = { { key = "default", label = "Open" }, { key = "reply", label = "Reply" } } }),
        note(2),
    })
    local copies = ui:all({ class = "toast-copy" })
    copies[1]:click()
    copies[2]:click()
    ui:find({ class = "toast-action" }):click()
    ui:all({ class = "toast-close" })[2]:click()

    local calls = ui:calls("mesh.notifications")
    h.expect(calls).count(4)
    h.expect({ calls[1].method, calls[1].args }).equals({ "invoke", { id = 3, action = "default" } })
    -- Without a default action, clicking the card only hides the popup.
    h.expect({ calls[2].method, calls[2].args }).equals({ "hide_popup", { id = 2 } })
    h.expect({ calls[3].method, calls[3].args }).equals({ "invoke", { id = 3, action = "reply" } })
    h.expect({ calls[4].method, calls[4].args }).equals({ "dismiss", { id = 2 } })
    for _, call in calls do
        h.expect(call.status).equals("completed")
    end
    h.expect(ui:diagnostics()).count(0)
end)

test("a provider without a limit pops up at most four of its newest notifications", function(h)
    local list = {}
    for id = 30, 1, -1 do
        -- Every third notification was already seen and is listed only.
        list[#list + 1] = note(id, { popup = id % 3 ~= 0 })
    end
    local ui = mount(h, list)
    local summaries = {}
    for _, el in ui:all({ class = "toast-summary" }) do
        summaries[#summaries + 1] = el.text
    end
    h.expect(summaries).equals({ "Message 29", "Message 28", "Message 26", "Message 25" })
end)

test("the configured limit, group order and sender counts reach banners", function(h)
    local ui = h.mount({ services = {
        ["mesh.notifications"] = { group_by_app = true, max_popups = 3, notifications = {
            note(5), note(4, { app_name = "Calendar" }), note(3), note(2, { app_name = "Chat" }),
        } },
    } })
    local labels = {}
    for i, app in ui:all({ class = "toast-app" }) do labels[i] = app.text end
    h.expect(labels).equals({ "Mail · 1/2", "Mail · 2/2", "Calendar" })
    ui:all({ class = "toast-close" })[2]:click()
    h.expect(ui:calls("mesh.notifications")[1].args.id).equals(3)
end)

test("stricter privacy clears current and departing cards before the next animation", function(h)
    local secret = note(7, { body = "Secret text", image = "/secret.png", app_icon = "/sender.png",
        actions = { { key = "default", label = "Open" }, { key = "reply", label = "Reply" } } })
    local ui = mount(h, { secret, note(6) })
    h.service("mesh.notifications", { notifications = { secret } })
    h.advance(32)
    h.expect(ui:text()).contains("Message 6")
    h.service("mesh.notifications", { banner_content = "app" })
    h.advance(32)
    h.expect(ui:text()).contains("Notification details hidden").contains("Mail")
    h.expect(ui:text()).lacks("Message 6").lacks("Secret text").lacks("Reply")
    h.expect(ui:find({ class = "toast-copy" }).attrs["aria-label"]).equals("Notification details hidden")
    h.expect(ui:all({ class = "toast-action", hidden = true })).count(0)
    h.service("mesh.notifications", { banner_content = "hide" })
    h.advance(32)
    h.expect(ui:text()).lacks("Mail")
    ui:find({ class = "toast-copy" }):click()
    h.expect(ui:calls("mesh.notifications")[1].method).equals("hide_popup")
    h.expect(ui:diagnostics()).count(0)
end)

for _, anchor in { "bottom", "bottom-left", "bottom-right", "top-left", "top-right" } do
    test(anchor .. " banners keep the newest message nearest the edge", function(h)
        local ui = h.mount({
            settings = { ["@mesh/glass-notifications#test"] = { surface = { anchor = anchor } } },
            services = { ["mesh.notifications"] = { notifications = { note(2), note(1) } } },
        })
        h.advance(600)
        local items = ui:all({ class = "toast-summary" })
        local bottom = string.sub(anchor, 1, 6) == "bottom"
        h.expect(items[1].text).equals(bottom and "Message 1" or "Message 2")
        h.expect(items[2].text).equals(bottom and "Message 2" or "Message 1")
        h.expect(items[1].rect.y).below(items[2].rect.y)
        h.expect(ui:diagnostics()).count(0)
    end)
end

test("odd senders and long text still render a usable card", function(h)
    local long = string.rep("A very long notification body that keeps going. ", 40)
    local ui = mount(h, {
        note(1, { app_name = "", app_icon = "", summary = string.rep("Headline ", 30), body = long, urgency = 2 }),
    })
    -- An unnamed sender falls back to the generic label and icon.
    h.expect(ui:find({ class = "toast-app" }).text).equals("Notifications")
    h.expect(ui:find({ class = "toast-app-icon", tag = "icon" }).attrs.name).equals("notifications")
    h.expect(ui:query({ class = "toast-critical" })).exists()
    local card = ui:find({ class = "toast" })
    h.expect(card.rect.width).equals(440)
    h.expect(ui:find({ class = "toast-close" }).visible).truthy()
end)

test("a removed toast fades out, ignores clicks, then leaves", function(h)
    local ui = mount(h, { note(2), note(1) })
    h.service("mesh.notifications", { notifications = { note(1) } })
    h.expect(ui:all({ class = "toast" })).count(2)
    h.expect(ui:query({ class = "toast-leaving" })).exists()

    -- The fading card's buttons no longer act on the closed notification.
    ui:all({ class = "toast-close" })[1]:click()
    h.expect(ui:calls()).count(0)

    h.advance(400)
    h.expect(ui:all({ class = "toast" })).count(1)
    h.expect(ui:text()).contains("Message 1").lacks("Message 2")
end)

test("the time shows how old each toast is", function(h)
    local ui = mount(h, { note(1, { time = os.time() - 5 * 60 }), note(2, { time = os.time() - 3 * 3600 }) })
    h.expect(ui:text()).contains("5 min ago").contains("3 h ago")
end)

test("an unrelated service change leaves the toasts in place", function(h)
    local ui = mount(h, { note(7, { actions = { { key = "reply", label = "Reply" } } }) })
    local quiet = false
    local m = ui:measure("dnd toggle", function()
        quiet = not quiet
        h.service("mesh.notifications", { dnd = quiet })
    end, { runs = 4 })
    h.expect(m.stages_ms.tree_build).equals(nil)
end)

test("an edited toast with the same actions is patched in place", function(h)
    local actions = { { key = "reply", label = "Reply" }, { key = "later", label = "Later" } }
    local ui = mount(h, { note(7, { actions = actions }) })
    local edited = false
    local m = ui:measure("summary edit", function()
        edited = not edited
        local summary = edited and "Edited" or "Message 7"
        h.service("mesh.notifications", { notifications = { note(7, { summary = summary, actions = actions }) } })
    end, { runs = 4 })
    h.expect(m.stages_ms.tree_build).equals(nil)
    h.expect(ui:find({ class = "toast-summary" }).text).equals(edited and "Edited" or "Message 7")
    local buttons = ui:all({ class = "toast-action" })
    h.expect(#buttons).equals(2)
    buttons[2]:click()
    h.expect(ui:calls("mesh.notifications")[1].args).equals({ id = 7, action = "later" })
end)

test("Zenith renders flat notification cards and retains dismissal", function(h)
    local ui = h.mount({
        props = { flat = true },
        theme = "@mesh/zenith",
        services = { ["mesh.notifications"] = { notifications = { note(15) } } },
    })
    h.advance(650)
    h.expect(ui:find({ class = "toast-flat" }).visible).equals(true)
    ui:find({ class = "toast-close" }):tap()
    h.expect(ui:calls("mesh.notifications")[1].method).equals("dismiss")
    h.expect(ui:diagnostics()).count(0)
end)

test("Minimal uses a compact flat card with sender and message", function(h)
    local ui = h.mount({
        props = { compact = true },
        theme = "@mesh/liquid-glass",
        services = { ["mesh.notifications"] = { notifications = { note(16, { body = "Image copied" }) } } },
    })
    h.advance(650)
    local card = ui:find({ class = "toast-compact" })
    h.expect(card.classes).contains("toast-flat")
    h.expect(ui:text()).contains("Mail").contains("Image copied")
    h.expect(ui:diagnostics()).count(0)
end)

local test = require("mesh.test")
local real_require = require

local function load_with(service)
    require = function(name)
        if name == "mesh.notifications@>=1.0" then
            if service == nil then
                error("service unavailable")
            end
            return service
        end
        return real_require(name)
    end
    local ok, result = pcall(real_require, "@mesh/notifications/model")
    require = real_require
    assert(ok, result)
    return result
end

test("unavailable service returns safe defaults and rejects actions", function(h)
    local notifications = load_with({ available = false, dnd = true, notifications = { { id = 1, summary = "x" } } })
    h.expect(notifications.status()).equals({
        available = false,
        dnd = false,
        dnd_until = 0,
        count = 0,
        popup_count = 0,
        count_text = "",
        has_unread = false,
        has_critical = false,
        state = "unavailable",
        icon = "notifications",
    })
    h.expect(notifications.list()).equals({})
    h.expect(notifications.set_dnd(true)).equals(false)
    h.expect(notifications.set_dnd_async(true)).equals(nil)
    h.expect(notifications.toggle_dnd()).equals(false)
    h.expect(notifications.dismiss(1)).equals(false)
    h.expect(notifications.invoke(1, "open")).equals(false)
    h.expect(notifications.hide_popup(1)).equals(false)
    h.expect(notifications.clear()).equals(false)
    h.expect(notifications.snooze(15)).equals(false)
end)

test("status reports count_text cap at 99+, critical state, and DND icon", function(h)
    local many = {}
    for i = 1, 105 do
        many[i] = { id = i, summary = "n", urgency = i == 100 and 2 or 1, popup = i <= 3 }
    end
    local svc = {
        available = true,
        dnd = false,
        dnd_until = 0,
        notifications = many,
    }
    local notifications = load_with(svc)
    local status = notifications.status()
    h.expect(status.count).equals(105)
    h.expect(status.popup_count).equals(3)
    h.expect(status.count_text).equals("99+")
    h.expect(status.has_unread).equals(true)
    h.expect(status.has_critical).equals(true)
    h.expect(status.state).equals("critical")
    h.expect(status.icon).equals("notifications")

    svc.dnd = true
    svc.dnd_until = 1700001800
    local quiet = notifications.status()
    h.expect(quiet.state).equals("dnd")
    h.expect(quiet.icon).equals("notifications-disabled")
    h.expect(quiet.dnd_until).equals(1700001800)

    svc.dnd = false
    svc.notifications = {}
    local empty = notifications.status()
    h.expect(empty.count_text).equals("0")
    h.expect(empty.state).equals("empty")
end)

test("list normalizes fields, separates default action, and supports popup_only", function(h)
    local notifications = load_with({
        available = true,
        dnd = false,
        notifications = {
            {
                id = 10,
                app_name = "Mail",
                app_icon = "/usr/share/icons/mail.png",
                image = "/tmp/avatar.png",
                summary = "Hello",
                body = "Body",
                urgency = 2,
                popup = true,
                time = 1700000000,
                actions = {
                    { key = "default", label = "" },
                    { key = "reply", label = "Reply" },
                    { key = "archive", label = "Archive" },
                },
            },
            {
                id = 11,
                app_name = "Chat",
                app_icon = "mail-unread",
                image = "",
                summary = "Older",
                body = "",
                urgency = 1,
                popup = false,
                time = 1699999000,
                actions = {},
            },
        },
    })

    local all = notifications.list()
    h.expect(all).count(2)
    h.expect(all[1].icon_path).equals("/usr/share/icons/mail.png")
    h.expect(all[1].icon_name).equals("notifications")
    h.expect(all[1].picture).equals("/tmp/avatar.png")
    h.expect(all[1].critical).equals(true)
    h.expect(all[1].default_action).equals("default")
    h.expect(all[1].actions).equals({
        { key = "reply", label = "Reply" },
        { key = "archive", label = "Archive" },
    })
    h.expect(all[1].has_actions).equals(true)

    h.expect(all[2].icon_path).equals("")
    h.expect(all[2].icon_name).equals("mail-unread")
    h.expect(all[2].critical).equals(false)
    h.expect(all[2].default_action).equals(nil)
    h.expect(all[2].has_actions).equals(false)

    local popups = notifications.list({ popup_only = true, max_actions = 1 })
    h.expect(popups).count(1)
    h.expect(popups[1].id).equals(10)
    h.expect(popups[1].actions).count(1)
end)

test("on_popup_shown subscribes safely and forwards normalized events", function(h)
    local listener = nil
    local unsubscribed = false
    local notifications = load_with({
        available = true,
        PopupShown = {
            on = function(_, cb)
                listener = cb
                return function()
                    unsubscribed = true
                end
            end,
        },
    })
    h.expect(notifications.on_popup_shown(nil)).equals(nil)

    local received = nil
    local unsub = notifications.on_popup_shown(function(event)
        received = event
    end)
    h.expect(type(unsub)).equals("function")
    listener({ id = 42, silent = true })
    h.expect(received).equals({ id = 42, silent = true })
    unsub()
    h.expect(unsubscribed).equals(true)
end)

test("actions validate arguments and dispatch to the service", function(h)
    local calls = {}
    local pending_handle = { await = function() return { status = "ok" } end }
    local svc = {
        available = true,
        dnd = false,
        set_dnd = function(enabled)
            calls[#calls + 1] = { "set_dnd", enabled }
            return pending_handle
        end,
        dismiss = function(id)
            calls[#calls + 1] = { "dismiss", id }
        end,
        invoke = function(id, action)
            calls[#calls + 1] = { "invoke", id, action }
        end,
        hide_popup = function(id)
            calls[#calls + 1] = { "hide_popup", id }
        end,
        clear = function()
            calls[#calls + 1] = { "clear" }
        end,
        snooze = function(minutes)
            calls[#calls + 1] = { "snooze", minutes }
        end,
    }
    local notifications = load_with(svc)

    h.expect(notifications.set_dnd(true)).equals(true)
    h.expect(notifications.set_dnd_async(false)).equals(pending_handle)
    h.expect(notifications.toggle_dnd()).equals(true)
    svc.dnd = true
    h.expect(notifications.toggle_dnd()).equals(true)
    h.expect(notifications.dismiss(7)).equals(true)
    h.expect(notifications.dismiss(0 / 0)).equals(false)
    h.expect(notifications.invoke(7, "reply")).equals(true)
    h.expect(notifications.invoke(7, "")).equals(false)
    h.expect(notifications.hide_popup(7)).equals(true)
    h.expect(notifications.clear()).equals(true)
    h.expect(notifications.snooze(0)).equals(false)
    h.expect(notifications.snooze(0 / 0)).equals(false)
    h.expect(notifications.snooze(30)).equals(true)
    h.expect(notifications.snooze(9999)).equals(true)

    h.expect(calls).equals({
        { "set_dnd", true },
        { "set_dnd", false },
        { "set_dnd", true },
        { "set_dnd", false },
        { "dismiss", 7 },
        { "invoke", 7, "reply" },
        { "hide_popup", 7 },
        { "clear" },
        { "snooze", 30 },
        { "snooze", 1440 },
    })
end)

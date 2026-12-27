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

test("groups are stable, include all actions, and never merge unnamed senders", function(h)
    local svc = { available = true, group_by_app = true, notifications = {
        { id = 6, app_name = "Mail", popup = true },
        { id = 5, app_name = "Chat", popup = true },
        { id = 4, app_name = " mail ", actions = { { key = "read", label = "Read" } } },
        { id = 3, app_name = "" },
        { id = 2, app_name = "Calendar" },
        { id = 1, app_name = "  " },
    } }
    local notifications = load_with(svc)
    local grouped = notifications.list()
    local ids = {}
    for i, item in grouped do ids[i] = item.id end
    h.expect(ids).equals({6, 4, 5, 3, 2, 1})
    h.expect(grouped[1].group_count).equals(2)
    h.expect(grouped[2].group_index).equals(2)
    h.expect(grouped[2].actions[1].key).equals("read")
    h.expect(grouped[4].group_count).equals(nil)
    h.expect(notifications.list({ limit = 2 })[2].id).equals(4)
    h.expect(notifications.list({ popup_only = true })[1].group_count).equals(nil)
    h.expect(notifications.status().count).equals(6)
    svc.group_by_app = false
    h.expect(notifications.list()[2].id).equals(5)
end)

test("banner privacy strips every content channel without mutating the inbox", function(h)
    local svc = { available = true, banner_content = "app", notifications = {
        { id = 7, app_name = "Mail", app_icon = "/sender.png", image = "/secret.png", image_data = "private",
          summary = "Subject", body = "Secret", urgency = 2, popup = true, time = 123,
          actions = { { key = "default" }, { key = "respond", label = "Reply to sender" } } }
    } }
    local notifications = load_with(svc)
    local preview = notifications.list({ popup_only = true })[1]
    h.expect(preview).equals({
        id = 7, app_name = "Mail", app_icon = "", icon_path = "", icon_name = "notifications",
        image = "", picture = "", summary = "", body = "", urgency = 1, critical = false,
        popup = true, time = 123, actions = {}, has_actions = false, redacted = true,
    })
    svc.banner_content = "hide"
    h.expect(notifications.list({ preview = true })[1].app_name).equals("")
    svc.banner_content = "unknown"
    h.expect(notifications.list({ popup_only = true })[1].app_name).equals("")
    local inbox = notifications.list()[1]
    h.expect(inbox.body).equals("Secret")
    h.expect(inbox.actions[1].label).equals("Reply to sender")
    svc.banner_content = "show"
    h.expect(notifications.list({ popup_only = true })[1].picture).equals("private")
end)

test("ambient previews use a localized fallback and never transform the unlocked inbox", function(h)
    local svc = { available = true, banner_content = "app", notifications = {
        { id = 7, app_name = "Mail", summary = "Private title", body = "Secret text" },
        { id = 6, app_name = "", summary = "Older title", body = "" },
    } }
    local model = load_with(svc)
    local items = model.previews(1, "Hidden")
    h.expect(items).count(1)
    h.expect(items[1].app_name).equals("Mail")
    h.expect(items[1].summary).equals("Hidden")
    h.expect(items[1].body).equals("")
    h.expect(model.previews(nil, "Hidden", true)[1].summary).equals("Mail")
    h.expect(model.previews(nil, "Hidden", true)[2].summary).equals("Hidden")
    svc.banner_content = "hide"
    h.expect(model.previews(nil, "Skryté", true)[1].summary).equals("Skryté")
    h.expect(model.list()[1].summary).equals("Private title")
    h.expect(model.list()[1].body).equals("Secret text")
end)

test("only explicit lock opt-in reveals a single bounded title", function(h)
    local svc = { available = true, notifications = {
        { id = 2, summary = "Hi\n\226\128\174there", body = "Secret", app_name = "Mail" },
        { id = 1, summary = "Older", body = "Older secret" },
    } }
    local notifications = load_with(svc)
    h.expect(notifications.lock_preview()).equals({ count = 2, title = "" })
    svc.lock_screen_content = "show"
    h.expect(notifications.lock_preview()).equals({ count = 2, title = "Hi there" })
    svc.notifications[1].summary = string.rep("š", 200)
    h.expect(notifications.lock_preview().title).equals(string.rep("š", 96) .. "…")
    svc.lock_screen_content = "unrecognized"
    h.expect(notifications.lock_preview()).equals({ count = 0, title = "" })
    svc.lock_screen_content = "hide"
    h.expect(notifications.lock_preview()).equals({ count = 0, title = "" })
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

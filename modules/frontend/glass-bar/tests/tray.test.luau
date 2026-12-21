local test = require("mesh.test")

test("the tray keeps extra items in its menu and activates by ID", function(h)
    local list = {}
    for i = 1, 5 do
        list[i] = { id = "app-" .. i, application_id = "demo", title = "Tray " .. i,
            status = i == 1 and "Passive" or "Active", icon_name = "settings",
            category = "ApplicationStatus", attention_icon_name = "", overlay_icon_name = "",
            tooltip_title = "", tooltip_text = "", icon_theme_path = "", menu = "", item_is_menu = false }
    end
    local ui = h.mount({ width = 1920, services = { ["mesh.tray"] = { available = true, items = list } } })
    h.advance(1000)
    local buttons = ui:all({ class = "tray-inline" })
    h.expect(buttons).count(3)
    buttons[1]:tap()
    h.expect(ui:calls("mesh.tray")[1].args.id).equals("app-2")
    ui:find({ ref = "glassTray" }):tap()
    h.advance(300)
    h.expect(ui:all({ class = "tray-app" })).count(5)
    ui:all({ class = "tray-app" })[5]:tap()
    h.expect(ui:calls("mesh.tray")[2].args.id).equals("app-5")
    h.expect(ui:diagnostics()).count(0)
end)

test("a passive Spotify item remains visible and clickable on its own", function(h)
    local item = { id = "spotify", application_id = "spotify-client", title = "spotify-launcher.tmp",
        status = "Passive", icon_name = "spotify-linux-32", category = "ApplicationStatus",
        attention_icon_name = "", overlay_icon_name = "", tooltip_title = "", tooltip_text = "",
        icon_theme_path = "", menu = "", item_is_menu = false }
    local ui = h.mount({ width = 1920, services = { ["mesh.tray"] = { available = true, items = { item } } } })
    h.advance(1000)
    ui:find({ class = "tray-inline" }):tap()
    h.expect(ui:calls("mesh.tray")[1].args.id).equals("spotify")
    h.expect(ui:diagnostics()).count(0)
end)

test("an empty tray takes no space", function(h)
    local ui = h.mount({ services = { ["mesh.tray"] = { available = true, items = {} } } })
    h.expect(ui:query({ ref = "glassTray" })).missing()
end)

test("notifications are accessible from the right panel", function(h)
    local ui = h.mount({ width = 1920 })
    h.advance(1000)
    h.expect(ui:query({ ref = "glassNotices" })).missing()
    ui:find({ ref = "glassControls" }):tap()
    h.advance(300)
    ui:find({ ref = "glassNotices" }):tap()
    h.advance(300)
    h.expect(ui:find({ class = "notice-column" })).exists()
    h.expect(ui:diagnostics()).count(0)
end)

test("the tray opens the selected app's menu and sends the chosen action back to it", function(h)
    local item = { id = "app-7", application_id = "demo", title = "Demo", status = "Active",
        category = "ApplicationStatus", icon_name = "settings", attention_icon_name = "",
        overlay_icon_name = "", tooltip_title = "", tooltip_text = "", icon_theme_path = "",
        menu = "/Menu", item_is_menu = false }
    local ui = h.mount({ width = 1920, services = { ["mesh.tray"] = { available = true, items = { item } } } })
    h.reply("mesh.tray", "menu_layout", { ok = true, entries = {
        { action = 3, label = "Unavailable", enabled = false, separator = false, checked = false, submenu = false },
        { action = 4, label = "", enabled = true, separator = true, checked = false, submenu = false },
        { action = 17, label = "Open", enabled = true, separator = false, checked = false, submenu = false },
    } })
    h.advance(500)
    ui:find({ ref = "glassTray" }):tap()
    h.advance(300)
    ui:find({ class = "tray-more" }):tap()
    h.advance(300)
    local layout = ui:calls("mesh.tray")[1]
    h.expect(layout.method).equals("menu_layout")
    h.expect(layout.args.id).equals("app-7")
    h.expect(layout.args.parent).equals(0)
    h.expect(ui:all({ class = "tray-divider" })).count(1)
    local actions = ui:all({ class = "tray-action" })
    h.expect(actions).count(2)
    actions[1]:tap()
    h.expect(ui:calls("mesh.tray")).count(1)
    actions[2]:tap()
    local click = ui:calls("mesh.tray")[2]
    h.expect(click.method).equals("menu_click")
    h.expect(click.args.id).equals("app-7")
    h.expect(click.args.action).equals(17)
    h.expect(ui:diagnostics()).count(0)
end)

test("menu-only items navigate submenus and fall back when the app has no layout", function(h)
    local item = { id = "app-8", application_id = "demo", title = "Demo", status = "Active",
        category = "ApplicationStatus", icon_name = "settings", attention_icon_name = "",
        overlay_icon_name = "", tooltip_title = "", tooltip_text = "", icon_theme_path = "",
        menu = "/Menu", item_is_menu = true }
    local ui = h.mount({ width = 1920, services = { ["mesh.tray"] = { available = true, items = { item } } } })
    h.reply("mesh.tray", "menu_layout", { ok = true, entries = {
        { action = 12, label = "Options", enabled = true, separator = false, checked = false, submenu = true },
    } })
    h.advance(500)
    ui:find({ class = "tray-inline" }):tap()
    h.advance(300)
    ui:find({ class = "tray-action" }):tap()
    h.advance(300)
    h.expect(ui:calls("mesh.tray")[2].args.parent).equals(12)
    ui:all({ class = "tray-action" })[1]:tap()
    h.advance(300)
    h.expect(ui:calls("mesh.tray")[3].args.parent).equals(0)
    ui:find({ ref = "glassTray" }):tap()
    h.advance(300)
    h.reply("mesh.tray", "menu_layout", { ok = false, entries = {} })
    ui:find({ class = "tray-inline" }):tap()
    h.advance(300)
    h.expect(ui:calls("mesh.tray")[5].method).equals("context_menu")
    h.expect(ui:diagnostics()).count(0)
end)

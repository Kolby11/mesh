local test = require("mesh.test")

test("desktop mounts the picker and spectrum", function(h)
    local installed = {}
    for _, id in { "org.kde.dolphin", "konsole", "firefox", "discord", "steam", "heroic", "musicbee" } do
        table.insert(installed, { id = id, name = id, icon = "", running = false, pinned = false, windows = 0, focused = false })
    end
    local ui = h.mount({ width = 1280, services = {
        ["mesh.apps"] = { installed = installed },
        ["mesh.visualizer"] = { active = true, available = true, bars = { 0.2, 0.4, 0.1, 0.75, 0.2, 0.44, 0.2, 0.1 } },
    } })
    h.advance(900)
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:find({class = "chronograph"}).visible).equals(true)
    h.expect(ui:find({class = "date"}).text).contains(tostring(os.date("*t", h.now()).year))
    local rows = ui:all({class = "shortcut"})
    h.expect(rows).count(7)
    rows[2]:focus()
    h.advance(300)
    h.expect(ui:all({class = "shortcut"})[2].focused).equals(true)
    rows[2]:hover()
    h.advance(350)
    rows[2]:tap()
    h.expect(ui:calls("mesh.apps")[1].args).equals({ id = "konsole" })
end)

test("missing apps are disabled and catalog changes resolve installed alternatives", function(h)
    local ui = h.mount({ width = 1024, output = { width = 1024, height = 720 },
        services = { ["mesh.apps"] = { installed = {}, apps = {} } } })
    h.advance(500)
    local rows = ui:all({class = "shortcut"})
    h.expect(rows).count(7)
    h.expect(rows[2].disabled).equals(true)
    h.service("mesh.apps", { installed = {
        { id = "kitty", name = "Kitty", icon = "", running = false, pinned = false, windows = 0, focused = false },
    } })
    h.advance(500)
    h.expect(ui:text()).contains("KITTY")
    -- The board scales down to this output, and `rect` ignores the scale.
    ui:all({class = "shortcut"})[2]:click()
    h.expect(ui:calls("mesh.apps")[1].args).equals({ id = "kitty" })
    h.expect(ui:diagnostics()).count(0)
end)

test("fractional shell scale preserves the date and launcher line boxes", function(h)
    local ui = h.mount({ width = 1920, output = { width = 1920, height = 1080 },
        settings = { shell = { fonts = { shell_scale = 75 } } },
        services = { ["mesh.apps"] = { installed = {
            { id = "kitty", name = "Kitty", icon = "", running = false, pinned = false, windows = 0, focused = false },
        } } },
    })
    h.advance(500)
    local title = ui:all({ class = "name" })[2]
    local detail = ui:all({ class = "detail" })[2]
    h.expect(title.text).equals("KITTY")
    h.expect(title.rect.height).equals(35)
    h.expect(detail.rect.height).equals(27)
    h.expect(ui:find({ class = "date" }).rect.height).equals(52)
    h.expect(ui:diagnostics()).count(0)
end)

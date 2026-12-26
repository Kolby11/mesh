local test = require("mesh.test")

local function wm(last)
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 1 }, { id = last or 3, name = "", windows = 1 } },
        },
    }
end

test("workspace buttons are announced with what they do", function(h)
    local ui = h.mount({ width = 1366, services = wm() })
    local desk = ui:find({ class = "fr-desk", name = "Workspace 3" })
    h.expect(desk.disabled).equals(false)
    desk:tap()
    h.expect(ui:calls("mesh.wm")[1].args.id).equals(3)
end)

test("the active Slovak workspace has a check and a full spoken label", function(h)
    local ui = h.mount({ width = 1366, services = wm(), settings = { shell = { i18n = { locale = "sk" } } } })
    ui:find({ ref = "frStart" }):tap()
    h.advance(500)
    local active = ui:find({ class = "fr-link", name = "Pracovná plocha 2 (aktuálna)" })
    local name = ui:find({ class = "fr-link-strong", text = "Pracovná plocha 2", hidden = true })
    local check
    for _, icon in ui:all({ class = "fr-link-check", hidden = true }) do
        if icon.rect.width > 0 then check = icon end
    end
    h.expect(check ~= nil).truthy()
    h.expect(name.rect.x + name.rect.width <= check.rect.x).truthy()
    h.expect(check.rect.x + check.rect.width <= active.rect.x + active.rect.width).truthy()
end)

test("without a window manager no workspace claims to be current", function(h)
    local ui = h.mount({ width = 1366 })
    for _, desk in ui:all({ class = "fr-desk" }) do
        h.expect(desk.disabled).equals(true)
        h.expect(desk.attrs["aria-pressed"]).equals("false")
    end
    ui:find({ ref = "frStart" }):tap()
    h.advance(500)
    h.expect(ui:find({ role = "button", name = "Workspace 1" }).disabled).equals(true)
end)

test("many open applications stay clear of the workspace buttons", function(h)
    local services = wm(8)
    local list = {}
    for index = 1, 14 do
        list[index] = { id = "app" .. index, name = "App " .. index, icon = "", pinned = false, running = true, focused = false, windows = 1 }
    end
    services["mesh.apps"] = { apps = list, installed = list }
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 }, services = services })
    h.advance(500)
    local first = ui:find({ role = "button", name = "Workspace 1" }).rect.x
    for _, task in ui:all({ class = "fr-task" }) do
        h.expect(task.rect.x + task.rect.width).below(first + 1)
    end
end)

test("swapping a menu pane from the keyboard keeps focus in the menu", function(h)
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 }, services = { ["mesh.session"] = { available = true } } })
    ui:find({ ref = "frStart" }):focus()
    ui:press("Enter")
    h.advance(500)
    for _, step in { { "menuAll", "menuBack" }, { "menuBack", "menuAll" }, { "menuShells", "shellsBack" }, { "shellsBack", "menuShells" }, { "menuOff", "offCancel" }, { "offCancel", "menuOff" } } do
        ui:find({ ref = step[1] }):focus()
        ui:press("Enter")
        h.advance(300)
        h.expect(ui:find({ ref = step[2] }).focused).equals(true)
    end
    ui:press("Escape")
    h.advance(500)
    for _, popup in ui:popups() do
        h.expect(popup.closing).equals(true)
    end
end)

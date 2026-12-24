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
    local desk = ui:find({ class = "mw-desk", name = "Workspace 3" })
    h.expect(desk.disabled).equals(false)
    desk:tap()
    h.expect(ui:calls("mesh.wm")[1].args.id).equals(3)
end)

test("without a window manager no workspace claims to be current", function(h)
    local ui = h.mount({ width = 1366 })
    for _, desk in ui:all({ class = "mw-desk" }) do
        h.expect(desk.disabled).equals(true)
        h.expect(desk.attrs["aria-pressed"]).equals("false")
    end
    ui:find({ ref = "mwStart" }):tap()
    h.advance(500)
    h.expect(ui:find({ role = "button", name = "Workspace 1" }).disabled).equals(true)
end)

test("swapping a menu pane from the keyboard keeps focus in the menu", function(h)
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 }, services = { ["mesh.session"] = { available = true } } })
    ui:find({ ref = "mwStart" }):focus()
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

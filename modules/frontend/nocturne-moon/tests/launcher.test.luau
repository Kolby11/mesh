local test = require("mesh.test")

local function open_popups(ui)
    local count = 0
    for _, popup in ui:popups() do
        if not popup.closing then count += 1 end
    end
    return count
end

test("the applications key opens the launcher and Escape returns to it", function(h)
    local ui = h.mount({ services = { ["mesh.apps"] = { installed = {
        { id = "files", name = "Files", icon = "", running = false, pinned = false, windows = 0, focused = false },
    } } } })
    h.advance(1000)
    ui:find({ ref = "glassLauncher" }):tap()
    h.advance(600)
    h.expect(open_popups(ui)).equals(1)
    h.expect(ui:find({ ref = "search" }).focused).truthy()
    ui:press("Escape")
    h.advance(600)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ ref = "glassLauncher" }).focused).truthy()

    ui:find({ ref = "glassLauncher" }):tap()
    h.advance(600)
    ui:find({ role = "menu-item", name = "Files" }):tap()
    h.advance(600)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:calls("mesh.apps")).count(1)
end)

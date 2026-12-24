local test = require("mesh.test")

-- A closed popover stays listed, marked closing, until its surface retires.
local function open_popups(ui)
    local count = 0
    for _, popup in ui:popups() do
        if not popup.closing then count += 1 end
    end
    return count
end

local function focused_name(ui, role)
    for _, element in ui:all({ role = role }) do
        if element.focused then return element.name end
    end
    return nil
end

local function open_menu(h, ui)
    ui:find({ ref = "okSample" }):press("ContextMenu")
    h.advance(300)
end

test("the menu key opens the menu with its first row focused", function(h)
    local ui = h.mount()
    h.expect(ui:diagnostics()).count(0)
    open_menu(h, ui)
    h.expect(open_popups(ui)).equals(1)
    local menu = ui:find({ class = "ok-menu" })
    h.expect(menu.role).equals("menu")
    h.expect(menu.attrs["aria-label"]).equals("Sample item actions")
    local names = {}
    for _, item in ui:all({ role = "menu-item" }) do names[#names + 1] = item.name end
    h.expect(names).equals({ "Open", "Open with…", "Rename", "Remove" })
    h.expect(ui:find({ role = "menu-item", name = "Open with…" }).disabled).truthy()
    h.expect(focused_name(ui, "menu-item")).equals("Open")
    h.expect(ui:find({ ref = "okSample" }).expanded).truthy()
end)

test("Shift+F10 opens it too, arrows skip a disabled row and Enter runs the choice", function(h)
    local ui = h.mount()
    ui:find({ ref = "okSample" }):press("F10", { shift = true })
    h.advance(300)
    h.expect(focused_name(ui, "menu-item")).equals("Open")
    ui:press("ArrowDown")
    h.advance(50)
    h.expect(focused_name(ui, "menu-item")).equals("Rename")
    ui:press("ArrowUp")
    h.advance(50)
    h.expect(focused_name(ui, "menu-item")).equals("Open")
    ui:press("Enter")
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ role = "status" }).text).equals("Chosen: open")
    h.expect(ui:find({ ref = "okSample" }).focused).truthy()
end)

test("Escape closes the menu and returns focus to its trigger", function(h)
    local ui = h.mount()
    open_menu(h, ui)
    ui:press("ArrowDown")
    ui:press("Escape")
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ ref = "okSample" }).focused).truthy()
    h.expect(ui:find({ role = "status" }).text).equals("")
end)

test("a press outside closes the menu", function(h)
    local ui = h.mount()
    open_menu(h, ui)
    ui:tap(310, 8)
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
end)

test("a primary press on the trigger keeps its own action", function(h)
    local ui = h.mount()
    ui:find({ ref = "okSample" }):tap()
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ role = "status" }).text).equals("Chosen: open")

    open_menu(h, ui)
    ui:press("Escape")
    h.advance(300)
    ui:find({ ref = "okSample" }):tap()
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
end)

test("the prompt focuses its field, wraps Tab, keeps a refused value and confirms with Enter", function(h)
    local ui = h.mount()
    open_menu(h, ui)
    ui:find({ role = "menu-item", name = "Rename" }):click()
    h.advance(300)
    h.expect(open_popups(ui)).equals(1)
    h.expect(ui:text()).contains("Rename item")
    h.expect(ui:text()).contains("Shown on the label.")
    local field = ui:find({ role = "text-input", name = "Name" })
    h.expect(field.focused).truthy()
    h.expect(field.value).equals("Mixtape")
    ui:press("Tab")
    h.expect(focused_name(ui, "button")).equals("Cancel")
    ui:press("Tab")
    h.expect(focused_name(ui, "button")).equals("Rename")
    ui:press("Tab")
    h.expect(ui:find({ role = "text-input", name = "Name" }).focused).truthy()

    ui:find({ role = "text-input", name = "Name" }):focus()
    for _ = 1, #"Mixtape" do ui:press("Backspace") end
    h.expect(ui:find({ role = "text-input", name = "Name" }).value).equals("")
    ui:find({ role = "button", name = "Rename" }):click()
    h.advance(100)
    h.expect(open_popups(ui)).equals(1)
    h.expect(ui:find({ role = "alert" }).text).equals("Enter a name.")

    ui:find({ role = "text-input", name = "Name" }):type("Side B")
    ui:press("Enter")
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ role = "status" }).text).equals("Renamed to Side B")
    h.expect(ui:find({ ref = "okSample" }).focused).truthy()
end)

test("a destructive dialog starts on Cancel and Escape leaves things alone", function(h)
    local ui = h.mount()
    open_menu(h, ui)
    ui:find({ role = "menu-item", name = "Remove" }):click()
    h.advance(300)
    h.expect(ui:text()).contains("Remove this item?")
    h.expect(focused_name(ui, "button")).equals("Cancel")
    ui:press("Escape")
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ role = "status" }).text).equals("")
    h.expect(ui:find({ ref = "okSample" }).focused).truthy()

    open_menu(h, ui)
    ui:find({ role = "menu-item", name = "Remove" }):click()
    h.advance(300)
    ui:find({ role = "button", name = "Remove" }):click()
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ role = "status" }).text).equals("Removed")
end)

test("Slovak strings and reduced motion", function(h)
    local ui = h.mount({ settings = { shell = { i18n = { locale = "sk" }, theme = { context = { motion = "reduced" } } } } })
    h.expect(ui:diagnostics()).count(0)
    open_menu(h, ui)
    local names = {}
    for _, item in ui:all({ role = "menu-item" }) do names[#names + 1] = item.name end
    h.expect(names).equals({ "Otvoriť", "Otvoriť v…", "Premenovať", "Odstrániť" })
    ui:find({ role = "menu-item", name = "Odstrániť" }):click()
    h.advance(300)
    h.expect(ui:text()).contains("Odstrániť túto položku?")
    h.expect(ui:find({ role = "button", name = "Zrušiť" })).exists()
end)

test("a press that lands after a menu or dialog was dismissed does nothing", function(h)
    local ui = h.mount()
    open_menu(h, ui)
    local row = ui:find({ role = "menu-item", name = "Open" })
    ui:press("Escape")
    row:click()
    h.advance(300)
    h.expect(ui:find({ role = "status" }).text).equals("")

    open_menu(h, ui)
    ui:find({ role = "menu-item", name = "Remove" }):click()
    h.advance(300)
    local confirm = ui:find({ role = "button", name = "Remove" })
    ui:press("Escape")
    confirm:click()
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ role = "status" }).text).equals("")
end)

local test = require("mesh.test")

local function mount(h, tasks, options)
    options = options or {}
    options.theme = "@bubblegum/theme"
    options.services = { ["mesh.calendar"] = { upcoming = {} }, ["mesh.tasks"] = { tasks = tasks } }
    return h.mount(options)
end

local function task(id, title, done, due)
    return { id = id, title = title, done = done == true, due = due or "", created = 0 }
end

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

local function menu_of(h, ui, title)
    ui:find({ role = "button", name = "Rename " .. title }):press("ContextMenu")
    h.advance(300)
end

test("the menu key opens a task's actions and Escape returns to the task", function(h)
    local ui = mount(h, { task("1", "Call Jana"), task("2", "Post letter", false, "2001-01-01") })
    menu_of(h, ui, "Call Jana")
    h.expect(open_popups(ui)).equals(1)
    h.expect(ui:find({ role = "menu" }).attrs["aria-label"]).equals("Actions for Call Jana")
    h.expect(focused_name(ui, "menu-item")).equals("Rename")
    h.expect(ui:find({ role = "menu-item", name = "No due date" }).disabled).truthy()
    ui:press("Escape")
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ role = "button", name = "Rename Call Jana" }).focused).truthy()
    h.expect(ui:calls("mesh.tasks")).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("the menu sets a due date and removes the task it was opened on", function(h)
    local ui = mount(h, { task("1", "Call Jana"), task("2", "Post letter", false, "2001-01-01") })
    menu_of(h, ui, "Post letter")
    ui:find({ role = "menu-item", name = "No due date" }):click()
    h.advance(300)
    menu_of(h, ui, "Post letter")
    local remove = ui:find({ role = "menu-item", name = "Remove" })
    remove:click()
    remove:click()
    h.advance(300)
    local calls = ui:calls("mesh.tasks")
    h.expect(calls).count(2)
    h.expect(calls[1].method).equals("set_due")
    h.expect(calls[1].args.id).equals("2")
    h.expect(calls[1].args.due).equals("")
    h.expect(calls[2].method).equals("remove")
    h.expect(calls[2].args.id).equals("2")
    h.expect(ui:find({ ref = "taskInput" }).focused).truthy()
end)

test("renaming from the menu puts focus in the name field", function(h)
    local ui = mount(h, { task("1", "Call Jana") })
    menu_of(h, ui, "Call Jana")
    ui:press("Enter")
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ ref = "renameInput" }).focused).truthy()
end)

test("clearing finished tasks asks first, starting on Cancel, and clears once", function(h)
    local ui = mount(h, { task("1", "Old", true), task("2", "Older", true) })
    ui:find({ role = "button", name = "Clear finished" }):click()
    h.advance(300)
    h.expect(ui:text()).contains("Clear 2 finished tasks?")
    h.expect(focused_name(ui, "button")).equals("Cancel")
    ui:press("Escape")
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ ref = "clearDone" }).focused).truthy()
    h.expect(ui:calls("mesh.tasks")).count(0)

    ui:find({ ref = "clearDone" }):click()
    h.advance(300)
    local confirm = ui:find({ ref = "clearTasksConfirm" })
    confirm:click()
    confirm:click()
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:calls("mesh.tasks")).count(1)
    h.expect(ui:calls("mesh.tasks")[1].method).equals("clear_done")
    h.expect(ui:find({ ref = "taskInput" }).focused).truthy()
end)

test("the menu and the dialog read in Slovak", function(h)
    local ui = mount(h, { task("1", "Daň", true) }, { settings = { shell = { i18n = { locale = "sk" } } } })
    ui:find({ role = "button", name = "Premenovať Daň" }):press("F10", { shift = true })
    h.advance(300)
    h.expect(ui:find({ role = "menu-item", name = "Termín zajtra" })).exists()
    ui:press("Escape")
    h.advance(300)
    ui:find({ ref = "clearDone" }):click()
    h.advance(300)
    h.expect(ui:text()).contains("Vymazať 1 hotovú úlohu?")
    h.expect(ui:diagnostics()).count(0)
end)

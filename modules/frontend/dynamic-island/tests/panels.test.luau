local test = require("mesh.test")

local function open(h, name, options)
    options = options or {}
    options.width = 1366
    options.output = { width = 1366, height = 768 }
    local ui = h.mount(options)
    h.advance(600)
    ui:find({ name = "Show all panels" }):click()
    h.advance(500)
    ui:find({ class = "st-tab", name = name }):click()
    h.advance(700)
    return ui
end

local function texts(elements)
    local list = {}
    for index, element in ipairs(elements) do list[index] = element.text end
    return list
end

local function add_note(h, ui, text)
    ui:find({ ref = "noteDraft" }):type(text)
    ui:press("Enter")
    h.advance(100)
end

test("the tab row holds every panel inside the island", function(h)
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 } })
    h.advance(600)
    ui:find({ name = "Show all panels" }):click()
    h.advance(500)
    local tabs = ui:all({ class = "st-tab" })
    h.expect(tabs).count(17)
    local island = ui:find({ class = "island" }).rect
    h.expect(tabs[1].rect.x).above(island.x)
    h.expect(tabs[17].rect.x + tabs[17].rect.width).below(island.x + island.width)
    h.expect(ui:diagnostics()).count(0)
end)

test("Notes adds, edits, pins and deletes notes", function(h)
    local ui = open(h, "Notes")
    h.expect(ui:text()).contains("No notes yet")
    add_note(h, ui, "Buy milk")
    add_note(h, ui, "Call Anna")
    h.expect(texts(ui:all({ class = "nn-text-label" }))).equals({ "Call Anna", "Buy milk" })
    h.expect(ui:find({ ref = "noteDraft" }).value).equals("")

    ui:find({ name = "Pin note: Buy milk" }):click()
    h.advance(100)
    h.expect(texts(ui:all({ class = "nn-text-label" }))).equals({ "Buy milk", "Call Anna" })
    h.expect(ui:find({ name = "Unpin note: Buy milk" }).pressed).equals(true)

    ui:find({ class = "nn-text", name = "Call Anna" }):click()
    h.advance(100)
    ui:find({ ref = "noteEdit" }):type(" tomorrow")
    ui:find({ name = "Save note" }):click()
    h.advance(100)
    h.expect(texts(ui:all({ class = "nn-text-label" }))).equals({ "Buy milk", "Call Anna tomorrow" })

    local glyphs = {}
    for _, node in ui:all({ class = "nn-key-glyph", hidden = true }) do glyphs[#glyphs + 1] = node.attrs.name end
    h.expect(glyphs).contains("pin").contains("unpin").contains("edit-delete")

    ui:find({ name = "Delete note: Buy milk" }):click()
    h.advance(100)
    h.expect(texts(ui:all({ class = "nn-text-label" }))).equals({ "Call Anna tomorrow" })
    h.expect(ui:diagnostics()).count(0)
end)

test("notes outlive their panel", function(h)
    local ui = open(h, "Notes")
    add_note(h, ui, "Still here")
    ui:find({ name = "Close the panel" }):click()
    h.advance(700)
    h.expect(ui:all({ class = "nn-notes" })).count(0)
    ui:find({ name = "Show all panels" }):click()
    h.advance(500)
    ui:find({ class = "st-tab", name = "Notes" }):click()
    h.advance(700)
    h.expect(texts(ui:all({ class = "nn-text-label" }))).equals({ "Still here" })
end)

test("Clipboard lists history and copies, removes, pauses and clears", function(h)
    local ui = open(h, "Clipboard", {
        services = { ["mesh.clipboard"] = { available = true, paused = false, entries = {
            { id = "2", text = "second\ncopy", time = h.now(), truncated = false },
            { id = "1", text = "first copy", time = h.now() - 120, truncated = true },
        } } },
    })
    h.expect(texts(ui:all({ class = "cb-entry-text" }))).equals({ "second copy", "first copy…" })
    h.expect(ui:text()).contains("2 min ago")

    ui:all({ class = "cb-entry" })[2]:click()
    h.advance(50)
    h.expect(ui:text()).contains("Copied")
    ui:find({ name = "Remove from history: second copy" }):click()
    h.advance(50)
    ui:find({ role = "switch", name = "Pause history" }):tap()
    h.advance(50)
    h.expect(ui:find({ role = "switch", name = "Pause history" }).checked).equals(true)
    ui:find({ name = "Clear history" }):click()
    h.advance(50)
    local calls = ui:calls("mesh.clipboard")
    h.expect(calls).count(4)
    h.expect(calls[1].method).equals("copy")
    h.expect(calls[1].args.id).equals("1")
    h.expect(calls[1].status).equals("completed")
    h.expect(calls[2].method).equals("remove")
    h.expect(calls[2].args.id).equals("2")
    h.expect(calls[3].method).equals("set_paused")
    h.expect(calls[3].args.paused).equals(true)
    h.expect(calls[4].method).equals("clear")
    h.advance(2000)
    h.expect(ui:text()).lacks("Copied")

    h.service("mesh.clipboard", { entries = {} })
    h.advance(50)
    h.expect(ui:text()).contains("History is paused; new copies are not kept")
    h.expect(ui:diagnostics()).count(0)
end)

test("Clipboard says when no provider is running", function(h)
    local ui = open(h, "Clipboard")
    h.expect(ui:text()).contains("Clipboard history is unavailable")
    h.expect(ui:find({ name = "Clear history" }).disabled).equals(true)
end)

test("Shortcuts lists the compositor keybinds, filters them and opens keybind help", function(h)
    local ui = open(h, "Shortcuts", {
        services = { ["mesh.wm-keybinds"] = { available = true, sections = {
            { name = "Windows", binds = {
                { mods = { "Super" }, key = "q", comment = "Close window" },
                { mods = { "Super", "Shift" }, key = "Return", comment = "Terminal" },
            } },
        } } },
    })
    h.expect(ui:find({ class = "sc-group-title" }).text).equals("Windows")
    h.expect(texts(ui:all({ class = "sc-label" }))).equals({ "Close window", "Terminal" })

    ui:find({ ref = "shortcutSearch" }):type("terminal")
    h.advance(50)
    h.expect(texts(ui:all({ class = "sc-label" }))).equals({ "Terminal" })
    h.expect(texts(ui:all({ class = "sc-keycap" }))).equals({ "Super", "Shift", "Enter" })

    ui:find({ ref = "shortcutSearch" }):type("zzzz")
    h.advance(50)
    h.expect(ui:all({ class = "sc-row" })).count(0)
    h.expect(ui:text()).contains("No shortcut matches")

    ui:find({ class = "sc-edit" }):click()
    h.advance(50)
    h.expect(ui:surface_requests("show")[1].surface).equals("@mesh/keybind-help")
    h.expect(ui:diagnostics()).count(0)
end)

test("the new panels are translated to Slovak", function(h)
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 },
        settings = { shell = { i18n = { locale = "sk" } } } })
    h.advance(600)
    ui:find({ name = "Zobraziť všetky panely" }):click()
    h.advance(500)
    ui:find({ class = "st-tab", name = "Poznámky" }):click()
    h.advance(700)
    h.expect(ui:text()).contains("Zatiaľ žiadne poznámky")
    ui:press("PageDown", { ctrl = true })
    h.advance(700)
    h.expect(ui:text()).contains("História schránky nie je dostupná")
    ui:press("PageDown", { ctrl = true })
    h.advance(700)
    h.expect(ui:find({ ref = "shortcutSearch" }).attrs["aria-label"]).equals("Hľadať skratky")
    h.expect(ui:diagnostics()).count(0)
end)

test("Shortcuts says when the window manager reports none", function(h)
    local ui = open(h, "Shortcuts")
    h.expect(ui:text()).contains("No window manager shortcuts to show")
    h.expect(ui:diagnostics()).count(0)
end)

test("Controls dims the sliders and the tiles of services that are missing", function(h)
    local ui = open(h, "Controls")
    local volume = ui:find({ role = "slider", name = "Volume" })
    local mute = ui:find({ role = "button", name = "Mute" })
    h.expect(volume.disabled).truthy()
    h.expect(mute.disabled).truthy()
    local off = 0
    for _, tile in ui:all({ class = "ct-tile-hit" }) do
        if tile.disabled then
            off += 1
            h.expect(tile.opacity).below(0.6)
        end
    end
    h.expect(off).above(0)
    h.service("mesh.audio", { percent = 40, muted = false })
    h.advance(200)
    local live = ui:find({ role = "slider", name = "Volume" })
    h.expect(live.disabled).falsy()
    h.expect(volume.opacity).below(live.opacity)
    h.expect(mute.opacity).below(ui:find({ role = "button", name = "Mute" }).opacity)
end)

test("Notifications dims Clear all while the list is empty", function(h)
    local ui = open(h, "Notifications", { services = { ["mesh.notifications"] = { notifications = {} } } })
    local clear = ui:find({ class = "nt-clear" })
    h.expect(clear.disabled).truthy()
    h.service("mesh.notifications", { notifications = { { id = 1, app_name = "Files", summary = "Copy complete" } } })
    h.advance(200)
    local live = ui:find({ class = "nt-clear" })
    h.expect(live.disabled).falsy()
    h.expect(clear.opacity).below(live.opacity)
end)

test("Calendar dims Today on the current month", function(h)
    local ui = open(h, "Calendar")
    local today = ui:find({ class = "cl-nav-today" })
    h.expect(today.disabled).truthy()
    ui:all({ class = "cl-nav-button" })[1]:click()
    h.advance(600)
    local live = ui:find({ class = "cl-nav-today" })
    h.expect(live.disabled).falsy()
    h.expect(today.opacity).below(live.opacity)
end)

test("Controls shows a dash instead of a level for a missing sound service or backlight", function(h)
    local ui = open(h, "Controls")
    local values = texts(ui:all({ class = "ct-level-value" }))
    h.expect(values).equals({ "—", "—" })
    h.service("mesh.audio", { percent = 0, muted = false })
    h.service("mesh.brightness", { level = 70 })
    h.advance(200)
    h.expect(texts(ui:all({ class = "ct-level-value" }))).equals({ "0%", "70%" })
end)

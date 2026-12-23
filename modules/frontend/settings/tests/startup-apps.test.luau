local test = require("mesh.test")

local function entries()
    return {
        { id = "agent", name = "Key agent", command = "agent --daemon", icon = "", enabled = true, removable = false },
        { id = "notes", name = "Notes", command = "notes", icon = "notes", enabled = false, removable = true },
    }
end

local function services()
    return {
        ["mesh.autostart"] = { available = true, entries = entries() },
        ["mesh.apps"] = { available = true, installed = {
            { id = "firefox", name = "Firefox", icon = "", pinned = false, running = false, focused = false, windows = 0 },
            { id = "notes", name = "Notes", icon = "", pinned = false, running = false, focused = false, windows = 0 },
            { id = "files", name = "Files", icon = "", pinned = false, running = false, focused = false, windows = 0 },
        } },
    }
end

local function mount(h, options)
    options = options or {}
    local ui = h.mount({ services = options.services or services(), settings = options.settings, width = 1200, output = { width = 1320, height = 900 } })
    h.advance(200)
    ui:find({ role = "tab", name = options.tab or "Startup apps" }):click()
    h.advance(300)
    return ui
end

local function calls(ui, method)
    local found = {}
    for _, call in ui:calls("mesh.autostart") do
        if call.method == method then found[#found + 1] = call end
    end
    return found
end

local function by_label(ui, role, label)
    for _, el in ui:all({ role = role }) do
        if el.attrs["aria-label"] == label then return el end
    end
    return nil
end

test("the page lists entries with their state and offers removal only for the user's own", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("Key agent")
    h.expect(ui:text()).contains("agent --daemon")
    h.expect(by_label(ui, "switch", "Key agent").checked).equals(true)
    h.expect(by_label(ui, "switch", "Notes").checked).equals(false)
    h.expect(by_label(ui, "button", "Remove Notes")).exists()
    h.expect(by_label(ui, "button", "Remove Key agent")).missing()
    h.expect(calls(ui, "refresh")).count(1)
    h.expect(ui:diagnostics()).count(0)
end)

test("toggling an entry switches it through the service", function(h)
    local ui = mount(h)
    by_label(ui, "switch", "Key agent"):click()
    h.advance(100)
    local set = calls(ui, "set_enabled")
    h.expect(set).count(1)
    h.expect(set[1].status).equals("completed")
    h.expect(set[1].args).equals({ id = "agent", enabled = false })

    by_label(ui, "switch", "Notes"):click()
    h.advance(100)
    h.expect(calls(ui, "set_enabled")[2].args).equals({ id = "notes", enabled = true })
end)

test("removing an entry calls remove and the row goes when the provider drops it", function(h)
    local ui = mount(h)
    by_label(ui, "button", "Remove Notes"):click()
    h.advance(100)
    local removed = calls(ui, "remove")
    h.expect(removed).count(1)
    h.expect(removed[1].args).equals({ id = "notes" })

    h.service("mesh.autostart", { entries = { entries()[1] } })
    h.advance(100)
    h.expect(by_label(ui, "switch", "Notes")).missing()
end)

test("installed apps not yet listed can be searched and added", function(h)
    local ui = mount(h)
    h.expect(by_label(ui, "button", "Add Firefox")).exists()
    h.expect(by_label(ui, "button", "Add Notes")).missing()
    ui:find({ role = "text-input", name = "Find an app" }):type("fil")
    h.advance(100)
    h.expect(by_label(ui, "button", "Add Firefox")).missing()
    by_label(ui, "button", "Add Files"):click()
    h.advance(100)
    local added = calls(ui, "add")
    h.expect(added).count(1)
    h.expect(added[1].args).equals({ app = "files" })
end)

test("an empty list and a missing provider are explained, in Slovak too", function(h)
    local state = services()
    state["mesh.autostart"].entries = {}
    local ui = mount(h, { services = state })
    h.expect(ui:text()).contains("No startup apps")

    local sk = mount(h, { services = {}, tab = "Aplikácie po spustení", settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(sk:text()).contains("Služba aplikácií po spustení nie je dostupná.")
    h.expect(sk:diagnostics()).count(0)
end)

test("a switch is reachable from the keyboard and Space toggles it", function(h)
    local ui = mount(h)
    by_label(ui, "switch", "Notes"):press(" ")
    h.advance(100)
    local set = calls(ui, "set_enabled")
    h.expect(set).count(1)
    h.expect(set[1].args).equals({ id = "notes", enabled = true })
end)

test("a refused change is reported", function(h)
    local ui = mount(h)
    h.reply("mesh.autostart", "remove", { ok = false, error = "denied" })
    by_label(ui, "button", "Remove Notes"):click()
    h.advance(100)
    h.expect(ui:text()).contains("The startup app could not be changed.")
end)

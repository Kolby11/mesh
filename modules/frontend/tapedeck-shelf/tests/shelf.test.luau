local test = require("mesh.test")

local TAPEDECK = "@tapedeck/theme"

local function place(id, label, path, extra)
    local record = { id = id, label = label, path = path, kind = "folder", role = "", custom = false, present = true }
    for key, value in extra or {} do record[key] = value end
    return record
end

local function standard()
    return {
        place("xdg:home", "kolby", "/home/kolby", { role = "home" }),
        place("xdg:desktop", "Desktop", "/home/kolby/Desktop", { role = "desktop" }),
        place("xdg:documents", "Documents", "/home/kolby/Documents", { role = "documents" }),
        place("xdg:music", "Music", "/home/kolby/Music", { role = "music" }),
        place("user:1", "Mixes", "/home/kolby/Mixes", { custom = true }),
        place("user:2", "setlist.txt", "/home/kolby/setlist.txt", { custom = true, kind = "file" }),
    }
end

local function mount(h, options)
    options = options or {}
    return h.mount({
        theme = TAPEDECK,
        props = options.props,
        settings = options.settings,
        output = options.output,
        safe_area = options.safe_area,
        services = { ["mesh.places"] = options.state or { can_open = true, places = standard() } },
    })
end

local function methods(calls)
    local names = {}
    for _, call in calls do names[#names + 1] = call.method end
    return names
end

local function last(calls)
    return calls[#calls]
end

-- A closed popover stays listed, marked closing, until its surface retires.
local function open_popups(ui)
    local count = 0
    for _, popup in ui:popups() do
        if not popup.closing then count += 1 end
    end
    return count
end

test("each place is a tape with its kind in the accessible name", function(h)
    local ui = mount(h)
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:find({ role = "button", name = "Home, folder" })).exists()
    h.expect(ui:find({ role = "button", name = "Documents, folder" })).exists()
    h.expect(ui:find({ role = "button", name = "setlist.txt, file" })).exists()
    h.expect(ui:query({ role = "button", name = "Desktop, folder" })).missing()
    h.expect(ui:all({ class = "shelf-stripe-media", hidden = true })).count(1)
    h.expect(ui:all({ class = "shelf-stripe-custom", hidden = true })).count(1)
    h.expect(ui:all({ class = "shelf-stripe-file", hidden = true })).count(1)
    h.expect(ui:find({ role = "button", name = "Add shortcut" })).exists()
    h.expect(methods(ui:calls("mesh.places"))).contains("refresh")
end)

test("the surface grows with the rack and the status strip", function(h)
    local ui = mount(h)
    local before = ui:find({ class = "shelf" }).rect.height
    local places = standard()
    places[#places + 1] = place("user:3", "Demos", "/home/kolby/Demos", { custom = true })
    h.service("mesh.places", { places = places })
    h.advance(100)
    local grown = ui:find({ class = "shelf" }).rect.height
    h.expect(grown).equals(before + 94)
    h.reply("mesh.places", "open", { ok = false, error = "open_failed" })
    ui:find({ role = "button", name = "Demos, folder" }):click()
    h.advance(100)
    h.expect(ui:find({ role = "status" }).text).equals("Demos could not be opened.")
    local strip = ui:find({ class = "shelf-lcd" })
    h.expect(strip.rect.x).above(ui:find({ class = "shelf-rack" }).rect.width)
    h.expect(ui:find({ class = "shelf" }).rect.height).equals(grown)
end)

test("a short output gets a second column instead of tapes under the deck", function(h)
    for _, height in { 480, 720 } do
        local ui = mount(h, {
            output = { width = 1280, height = height },
            safe_area = { bottom = height - 480 },
        })
        h.advance(100)
        h.expect(ui:find({ class = "shelf-rack" }).rect.width).equals(276)
        h.expect(ui:find({ class = "shelf" }).rect.height).below(480)
    end
end)

test("props choose the home tape, the extra folders and the rack width", function(h)
    local ui = mount(h, { props = { show_home = false, show_extras = true, columns = 2 } })
    h.expect(ui:query({ role = "button", name = "Home, folder" })).missing()
    h.expect(ui:find({ role = "button", name = "Desktop, folder" })).exists()
    h.expect(ui:find({ class = "shelf-rack" }).rect.width).equals(276)
end)

test("a click opens the place and a refusal is explained", function(h)
    local ui = mount(h)
    ui:find({ role = "button", name = "Documents, folder" }):click()
    h.advance(50)
    local call = last(ui:calls("mesh.places"))
    h.expect(call.method).equals("open")
    h.expect(call.args.id).equals("xdg:documents")
    h.expect(call.status).equals("completed")
    h.expect(ui:query({ class = "shelf-lcd" })).missing()

    h.reply("mesh.places", "open", { ok = false, error = "open_not_permitted" })
    ui:find({ role = "button", name = "Music, folder" }):click()
    h.advance(50)
    h.expect(ui:find({ role = "status" }).text).contains("Opening is switched off")
    h.advance(9000)
    h.expect(ui:query({ class = "shelf-lcd" })).missing()
end)

test("a missing place stays on the rack, is not opened and asks for a new check", function(h)
    local places = standard()
    places[5].present = false
    local ui = mount(h, { state = { places = places } })
    local tape = ui:find({ role = "button", name = "Mixes, not found" })
    h.expect(tape.classes).contains("shelf-tape-missing")
    local before = #ui:calls("mesh.places")
    tape:click()
    h.advance(50)
    local calls = ui:calls("mesh.places")
    h.expect(#calls).equals(before + 1)
    h.expect(last(calls).method).equals("refresh")
    h.expect(ui:find({ role = "status" }).text).contains("Mixes is no longer there")
end)

test("the menu key opens the tape's actions and Escape returns focus to it", function(h)
    local ui = mount(h)
    local tape = ui:find({ role = "button", name = "Mixes, folder" })
    tape:press("ContextMenu")
    h.advance(300)
    h.expect(open_popups(ui)).equals(1)
    h.expect(ui:find({ class = "ok-menu" }).attrs["aria-label"]).equals("Actions for Mixes")
    local labels = {}
    for _, item in ui:all({ class = "ok-menu-item" }) do labels[#labels + 1] = item.name end
    h.expect(labels).equals({ "Open", "Rename…", "Remove shortcut", "Add shortcut…", "Check folders again" })
    h.expect(ui:find({ class = "ok-menu-item", name = "Open" }).focused).truthy()
    ui:press("Escape")
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ role = "button", name = "Mixes, folder" }).focused).truthy()
end)

test("a missing shortcut's menu starts on Rename, since Open is off", function(h)
    local places = standard()
    places[5].present = false
    local ui = mount(h, { state = { places = places } })
    ui:find({ role = "button", name = "Mixes, not found" }):press("ContextMenu")
    h.advance(300)
    h.expect(ui:find({ class = "ok-menu-item", name = "Open" }).disabled).truthy()
    h.expect(ui:find({ class = "ok-menu-item", name = "Rename…" }).focused).truthy()
end)

test("each tape's menu lists that tape's actions, one after another", function(h)
    local ui = mount(h)
    local function rows()
        local labels = {}
        for _, item in ui:all({ class = "ok-menu-item" }) do labels[#labels + 1] = item.name end
        return labels
    end
    ui:find({ role = "button", name = "Documents, folder" }):press("ContextMenu")
    h.advance(300)
    h.expect(rows()).equals({ "Open", "Add shortcut…", "Check folders again" })
    ui:press("Escape")
    h.advance(300)
    ui:find({ role = "button", name = "setlist.txt, file" }):press("ContextMenu")
    h.advance(300)
    h.expect(ui:find({ class = "ok-menu" }).attrs["aria-label"]).equals("Actions for setlist.txt")
    h.expect(rows()).equals({ "Open", "Rename…", "Remove shortcut", "Add shortcut…", "Check folders again" })
    h.expect(ui:find({ class = "ok-menu-item", name = "Open" }).focused).truthy()
    ui:find({ class = "ok-menu-item", name = "Rename…" }):click()
    h.advance(300)
    h.expect(ui:find({ role = "text-input", name = "Name" }).focused).truthy()
    h.expect(ui:find({ role = "text-input", name = "Name" }).value).equals("setlist.txt")
end)

test("a standard folder offers no rename or remove", function(h)
    local ui = mount(h)
    ui:find({ role = "button", name = "Documents, folder" }):press("F10", { shift = true })
    h.advance(300)
    local labels = {}
    for _, item in ui:all({ class = "ok-menu-item" }) do labels[#labels + 1] = item.name end
    h.expect(labels).equals({ "Open", "Add shortcut…", "Check folders again" })
    h.expect(ui:find({ class = "ok-menu-item", name = "Open" }).focused).truthy()
    ui:press("Enter")
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    local call = last(ui:calls("mesh.places"))
    h.expect(call.method).equals("open")
    h.expect(call.args.id).equals("xdg:documents")
end)

test("adding a shortcut sends the path and keeps the dialog open on a bad one", function(h)
    local ui = mount(h)
    ui:find({ role = "button", name = "Add shortcut" }):click()
    h.advance(300)
    h.expect(open_popups(ui)).equals(1)
    h.expect(ui:text()).contains("Add a shortcut")
    local field = ui:find({ role = "text-input", name = "Path" })
    h.expect(field.focused).truthy()

    h.reply("mesh.places", "add", { ok = false, error = "not_found" })
    field:type("~/Nowhere")
    ui:press("Enter")
    h.advance(100)
    local call = last(ui:calls("mesh.places"))
    h.expect(call.method).equals("add")
    h.expect(call.args.path).equals("~/Nowhere")
    h.expect(open_popups(ui)).equals(1)
    h.expect(ui:find({ role = "alert" }).text).contains("Nothing is at that path")

    h.reply("mesh.places", "add", { ok = true })
    ui:find({ role = "button", name = "Add" }):click()
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ role = "button", name = "Add shortcut" }).focused).truthy()
end)

test("F2 renames one of the user's shortcuts", function(h)
    local ui = mount(h)
    ui:find({ role = "button", name = "Mixes, folder" }):press("F2")
    h.advance(300)
    local field = ui:find({ role = "text-input", name = "Name" })
    h.expect(field.value).equals("Mixes")
    field:type(" 2")
    ui:find({ role = "button", name = "Rename" }):click()
    h.advance(300)
    local call = last(ui:calls("mesh.places"))
    h.expect(call.method).equals("rename")
    h.expect(call.args.id).equals("user:1")
    h.expect(call.args.label).equals("Mixes 2")
    h.expect(open_popups(ui)).equals(0)
end)

test("Delete asks before removing and Cancel removes nothing", function(h)
    local ui = mount(h)
    ui:find({ role = "button", name = "setlist.txt, file" }):press("Delete")
    h.advance(300)
    h.expect(ui:text()).contains("Remove setlist.txt?")
    ui:find({ role = "button", name = "Cancel" }):click()
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
    h.expect(methods(ui:calls("mesh.places"))).lacks("remove")
    h.expect(ui:find({ role = "button", name = "setlist.txt, file" }).focused).truthy()

    ui:find({ role = "button", name = "setlist.txt, file" }):press("Delete")
    h.advance(300)
    ui:find({ role = "button", name = "Remove" }):click()
    h.advance(300)
    local call = last(ui:calls("mesh.places"))
    h.expect(call.method).equals("remove")
    h.expect(call.args.id).equals("user:2")
    h.expect(open_popups(ui)).equals(0)
    h.expect(ui:find({ role = "button", name = "Add shortcut" }).focused).truthy()
end)

test("standard folders ignore F2 and Delete", function(h)
    local ui = mount(h)
    local tape = ui:find({ role = "button", name = "Documents, folder" })
    tape:press("F2")
    tape:press("Delete")
    h.advance(300)
    h.expect(open_popups(ui)).equals(0)
end)

test("without a places service the rack says so and offers nothing to add", function(h)
    local ui = h.mount({ theme = TAPEDECK })
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:all({ class = "shelf-tape" })).count(0)
end)

test("Slovak strings", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:find({ role = "button", name = "Domov, priečinok" })).exists()
    h.expect(ui:find({ role = "button", name = "setlist.txt, súbor" })).exists()
    ui:find({ role = "button", name = "Pridať odkaz" }):click()
    h.advance(300)
    h.expect(ui:text()).contains("Pridať odkaz")
    h.expect(ui:find({ role = "button", name = "Zrušiť" })).exists()
    h.expect(ui:find({ role = "button", name = "Pridať" })).exists()
end)

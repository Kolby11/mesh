local test = require("mesh.test")

local function app(id, name, extra)
    local entry = { id = id, name = name, icon = "", pinned = false, running = false, focused = false }
    for key, value in extra or {} do
        entry[key] = value
    end
    return entry
end

local function services()
    local installed = {
        app("calc", "Calculator"), app("files", "Files", { pinned = true }), app("firefox", "Firefox", { pinned = true }),
        app("fonts", "Font Viewer"), app("mail", "Mail"), app("maps", "Maps"), app("music", "Music"),
        app("notes", "Notes"), app("photos", "Photos"), app("term", "Terminal", { pinned = true }),
    }
    return {
        ["mesh.apps"] = {
            apps = { app("files", "Files", { pinned = true }), app("firefox", "Firefox", { pinned = true, running = true }), app("term", "Terminal", { pinned = true }) },
            installed = installed,
        },
        ["mesh.media"] = {
            title = "Blue Monday", artist = "New Order", player = "mpv",
            playback_state = "paused", position = 60, length = 240,
        },
    }
end

local function mount(h, options)
    options = options or {}
    options.services = options.services or services()
    local ui = h.mount(options)
    h.advance(600)
    return ui
end

local function wedges(ui)
    local list = {}
    for _, node in ui:all({ class = "wedge", hidden = true }) do
        if node.attrs["aria-label"] ~= nil and not table.find(node.classes, "media-wedge") then
            list[#list + 1] = node.attrs["aria-label"]
        end
    end
    return list
end

local function search(ui, text)
    ui:find({ role = "text-input", name = "Search applications" }):type(text)
end

test("the ring offers the pinned and running applications", function(h)
    local ui = mount(h)
    h.expect(wedges(ui)).equals({ "Files", "Firefox", "Terminal" })
    h.expect(ui:find({ class = "hub-time" }).text).contains(os.date("%M", h.now()))
    h.expect(ui:diagnostics()).count(0)
end)

test("without window data the ring falls back to the pinned applications", function(h)
    local state = services()
    state["mesh.apps"].apps = {}
    local ui = mount(h, { services = state })
    h.expect(wedges(ui)).equals({ "Files", "Firefox", "Terminal" })
end)

test("typing searches every installed application", function(h)
    local ui = mount(h)
    search(ui, "f")
    h.expect(wedges(ui)).equals({ "Files", "Firefox", "Font Viewer" })
    h.expect(ui:find({ class = "hub-more" }).text).equals("Searching all apps")
    search(ui, "zz")
    h.expect(wedges(ui)).count(0)
    h.expect(ui:find({ class = "hub-more" }).text).equals("No app matches")
end)

test("a search with more matches than wedges says how many there are", function(h)
    local state = services()
    local installed = state["mesh.apps"].installed
    for index = 1, 4 do
        installed[#installed + 1] = app("tool" .. index, "Tool " .. index)
    end
    local ui = mount(h, { services = state })
    search(ui, "o")
    h.expect(wedges(ui)).count(8)
    h.expect(ui:find({ class = "hub-more" }).text).equals("8 of 9 apps · keep typing")
end)

test("Enter launches the first match and closes the launcher with an empty field", function(h)
    local ui = mount(h)
    search(ui, "fire")
    ui:press("Enter")
    h.advance(50)
    local calls = ui:calls("mesh.apps")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("activate")
    h.expect(calls[1].args.id).equals("firefox")
    h.expect(ui:surface_requests("hide")[1].surface).equals("@mesh/radial-launcher")
    h.expect(ui:find({ role = "text-input", name = "Search applications" }).value).equals("")
    h.expect(wedges(ui)).equals({ "Files", "Firefox", "Terminal" })
end)

test("Escape closes the launcher with its results and reopens with an empty search", function(h)
    local ui = mount(h)
    search(ui, "fire")
    ui:press("Escape")
    h.advance(50)
    h.expect(ui:surface_requests("hide")).count(1)
    h.expect(ui:surface_requests("hide")[1].surface).equals("@mesh/radial-launcher")
    h.expect(wedges(ui)).equals({ "Firefox" })
    ui:hide()
    h.advance(600)
    ui:show()
    h.advance(600)
    h.expect(ui:find({ role = "text-input", name = "Search applications" }).value).equals("")
    h.expect(wedges(ui)).equals({ "Files", "Firefox", "Terminal" })
    h.expect(ui:diagnostics()).count(0)
end)

test("clicking outside the ring closes the launcher", function(h)
    local ui = mount(h)
    ui:find({ role = "button", name = "Close launcher" }):click()
    h.expect(ui:surface_requests("hide")[1].surface).equals("@mesh/radial-launcher")
end)

test("the media wedges drive the player", function(h)
    local ui = mount(h)
    ui:find({ role = "button", name = "Play" }):click()
    ui:find({ role = "button", name = "Next track" }):click()
    ui:find({ role = "button", name = "Previous track" }):click()
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("play_pause")
    h.expect(calls[2].method).equals("next")
    h.expect(calls[3].method).equals("previous")
    h.service("mesh.media", { playback_state = "playing" })
    h.expect(ui:find({ role = "button", name = "Pause" })).exists()
end)

test("the media wedges do nothing without a player", function(h)
    local state = services()
    state["mesh.media"] = nil
    local ui = mount(h, { services = state })
    ui:find({ role = "button", name = "Play" }):click()
    h.expect(ui:calls("mesh.media")).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("the launcher reads in Slovak", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:find({ role = "text-input", name = "Hľadať aplikácie" })).exists()
    h.expect(ui:find({ role = "button", name = "Zavrieť spúšťač" })).exists()
    h.expect(ui:find({ role = "button", name = "Prehrať" })).exists()
    ui:find({ role = "text-input", name = "Hľadať aplikácie" }):type("zz")
    h.expect(ui:find({ class = "hub-more" }).text).equals("Žiadna aplikácia")
    h.expect(ui:diagnostics()).count(0)
end)

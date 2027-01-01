local test = require("mesh.test")

local function app(id, name, running, pinned)
    return { id = id, name = name, icon = "", running = running or false, pinned = pinned or false,
        windows = running and 1 or 0, focused = false }
end

local FILES, KITTY = app("files", "Files", true), app("kitty", "Kitty", false, true)

local function open(h, settings)
    local ui = h.mount({
        width = 1440,
        output = { width = 1440, height = 900 },
        settings = settings,
        services = { ["mesh.apps"] = {
            available = true,
            apps = { FILES, KITTY },
            installed = { FILES, KITTY, app("code", "Visual Studio Code"), app("decoder", "Decoder"),
                app("codium", "Codium"), app("calc", "Calculator"), app("maps", "Maps"), app("mail", "Mail") },
        } },
    })
    h.advance(600)
    ui:all({ class = "st-glyph-button" })[1]:click()
    h.advance(500)
    ui:find({ class = "st-tab", name = "Apps" }):click()
    h.advance(900)
    return ui
end

local function names(ui)
    local list = {}
    for _, tile in ui:all({ class = "ln-tile" }) do list[#list + 1] = tile.attrs["aria-label"] end
    return list
end

local function launched(ui)
    local calls = {}
    for _, call in ui:calls("mesh.apps") do calls[#calls + 1] = call.method end
    return calls
end

test("typing searches every installed app and Enter launches the best match", function(h)
    local ui = open(h)
    h.expect(names(ui)).equals({ "Files", "Kitty" })
    local field = ui:find({ ref = "launcherSearch" })
    h.expect(field.focused).equals(true)
    field:type("COD")
    h.advance(300)
    h.expect(names(ui)).equals({ "Codium", "Visual Studio Code", "Decoder" })
    h.expect(ui:find({ class = "ln-tile-on" }).attrs["aria-label"]).equals("Codium")
    ui:press("ArrowRight")
    h.advance(50)
    h.expect(ui:find({ class = "ln-tile-on" }).attrs["aria-label"]).equals("Visual Studio Code")
    ui:press("Enter")
    h.advance(900)
    h.expect(launched(ui)).equals({ "activate" })
    h.expect(ui:query({ class = "ln-launcher" })).missing()
    h.expect(ui:diagnostics()).count(0)
end)

test("Enter launches nothing before a choice, and arrows make one", function(h)
    local ui = open(h)
    ui:press("Enter")
    h.advance(50)
    h.expect(launched(ui)).count(0)
    ui:press("ArrowDown")
    h.advance(50)
    h.expect(ui:find({ class = "ln-tile-on" }).attrs["aria-label"]).equals("Files")
end)

test("clearing a search without matches brings the apps back", function(h)
    local ui = open(h)
    ui:find({ ref = "launcherSearch" }):type("zzz")
    h.advance(300)
    h.expect(names(ui)).count(0)
    h.expect(ui:find({ class = "ln-empty-text" }).attrs.content).equals("No results")
    ui:find({ class = "ln-clear" }):click()
    h.advance(300)
    h.expect(names(ui)).equals({ "Files", "Kitty" })
    h.expect(ui:find({ ref = "launcherSearch" }).focused).equals(true)
end)

test("Escape closes the launcher", function(h)
    local ui = open(h)
    ui:press("Escape")
    h.advance(900)
    h.expect(ui:query({ class = "ln-launcher" })).missing()
end)

test("Apps grid keeps equal left and right padding, top scroll clearance, and 2D tile arrow focus", function(h)
    local ui = open(h)
    -- Two pinned apps center symmetrically inside the minimum island width.
    local island = ui:find({ class = "island" }).rect
    local scroll = ui:find({ class = "ln-grid-scroll" }).rect
    local tiles = ui:all({ class = "ln-tile" })
    h.expect(tiles).count(2)
    h.expect(tiles[1].rect.y - scroll.y).above(5)
    local left_two = tiles[1].rect.x - island.x
    local right_two = (island.x + island.width) - (tiles[2].rect.x + tiles[2].rect.width)
    h.expect(math.abs(left_two - right_two)).below(2)

    -- Switching to All applications (6 columns across 8 apps) keeps symmetric left/right padding and 2D tile arrows.
    ui:find({ class = "ln-all" }):click()
    h.advance(700)
    island = ui:find({ class = "island" }).rect
    scroll = ui:find({ class = "ln-grid-scroll" }).rect
    tiles = ui:all({ class = "ln-tile" })
    h.expect(tiles).count(8)
    h.expect(tiles[1].rect.y - scroll.y).above(5)
    local left_six = tiles[1].rect.x - island.x
    local right_six = (island.x + island.width) - (tiles[6].rect.x + tiles[6].rect.width)
    h.expect(math.abs(left_six - right_six)).below(2)

    -- Direct keyboard focus on the tiles supports 2D arrow navigation.
    tiles[1]:focus()
    h.advance(50)
    ui:press("ArrowRight")
    h.advance(50)
    h.expect(ui:all({ class = "ln-tile" })[2].focused).equals(true)
    ui:press("ArrowDown")
    h.advance(50)
    h.expect(ui:all({ class = "ln-tile" })[8].focused).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

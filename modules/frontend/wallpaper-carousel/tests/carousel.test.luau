local test = require("mesh.test")

local DIRECTORY = "/home/user/Pictures/Wallpapers"

local function paper(name)
    return { path = DIRECTORY .. "/" .. name .. ".jpg", name = name, thumbnail = "", panorama = "", color = "#336699" }
end

local function papers(count)
    local list = {}
    for index = 1, count do
        list[index] = paper(string.format("wall-%02d", index))
    end
    return list
end

local function mount(h, list, options)
    options = options or {}
    options.services = { ["mesh.wallpapers"] = { directory = DIRECTORY, wallpapers = list } }
    return h.mount(options)
end

local function caption(ui)
    return ui:find({ class = "caption-text" }).text
end

-- Visible cards left to right; the transparent buffer cards are left out.
local function strip(ui)
    local names = {}
    for _, card in ui:all({ class = "card" }) do
        if not table.find(card.classes, "card-buffer") then
            names[#names + 1] = card.name
        end
    end
    return names
end

local function hiding(ui)
    return #ui:all({ class = "mesh-surface-exiting", hidden = true }) > 0
end

test("the strip opens on the wallpaper in use", function(h)
    local ui = mount(h, papers(20), {
        settings = { shell = { render = { backdrop = { image = DIRECTORY .. "/wall-12.jpg" } } } },
    })
    h.expect(caption(ui)).equals("wall-12")
    h.expect(strip(ui)).equals({
        "Use wall-09 as wallpaper",
        "Use wall-10 as wallpaper",
        "Use wall-11 as wallpaper",
        "wall-12, current wallpaper",
        "Use wall-13 as wallpaper",
        "Use wall-14 as wallpaper",
        "Use wall-15 as wallpaper",
    })
    local centre = ui:find({ class = "card-selected" })
    h.expect(centre.attrs["aria-pressed"]).equals("true")
    h.expect(#ui:all({ class = "card", hidden = true })).equals(9)
end)

test("arrows and page keys browse an endless strip", function(h)
    local ui = mount(h, papers(20))
    h.expect(caption(ui)).equals("wall-01")
    ui:press("ArrowRight")
    h.expect(caption(ui)).equals("wall-02")
    ui:press("ArrowLeft")
    ui:press("ArrowLeft")
    h.expect(caption(ui)).equals("wall-20")
    -- A page is every visible card: three each side plus the centre.
    ui:press("PageDown")
    h.expect(caption(ui)).equals("wall-07")
    ui:press("PageUp")
    h.expect(caption(ui)).equals("wall-20")
    h.expect(hiding(ui)).falsy()
    h.expect(ui:diagnostics()).count(0)
end)

test("clicking a side card centres it; the centre card applies and closes", function(h)
    local ui = mount(h, papers(20))
    local cards = ui:all({ class = "card" })
    -- The transparent buffer card at the edge does nothing.
    cards[1]:click()
    h.expect(caption(ui)).equals("wall-01")
    ui:find({ role = "button", name = "Use wall-03 as wallpaper" }):click()
    h.expect(caption(ui)).equals("wall-03")
    h.expect(hiding(ui)).falsy()
    ui:find({ class = "card-selected" }):click()
    h.expect(hiding(ui)).truthy()
end)

test("with close_on_apply off, Enter applies and the carousel stays", function(h)
    local ui = mount(h, papers(4), { props = { close_on_apply = false } })
    ui:press("ArrowRight")
    ui:press("Enter")
    h.advance(300)
    h.expect(hiding(ui)).falsy()
    h.expect(caption(ui)).equals("wall-02")
    ui:press("Escape")
    h.expect(hiding(ui)).truthy()
end)

test("small folders: one picture, then none", function(h)
    local ui = mount(h, { paper("only") })
    h.expect(caption(ui)).equals("only")
    h.expect(strip(ui)).equals({ "Use only as wallpaper" })
    ui:press("ArrowRight")
    h.expect(caption(ui)).equals("only")

    h.service("mesh.wallpapers", { wallpapers = {} })
    h.expect(ui:all({ class = "card" })).count(0)
    h.expect(ui:text()).equals({ "No images found in " .. DIRECTORY })
    -- Keys on an empty strip do nothing.
    ui:press("ArrowRight")
    ui:press("Enter")
    h.expect(hiding(ui)).falsy()
end)

test("an unreadable folder or missing provider says so", function(h)
    local ui = h.mount()
    h.expect(ui:text()).equals({ "The wallpaper folder could not be read" })
    h.service("mesh.wallpapers", { available = false, directory = DIRECTORY })
    h.expect(ui:text()).equals({ "The wallpaper folder could not be read" })
    h.service("mesh.wallpapers", { available = true, wallpapers = papers(3) })
    h.expect(caption(ui)).equals("wall-01")
end)

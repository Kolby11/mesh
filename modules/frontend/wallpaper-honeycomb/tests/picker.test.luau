local test = require("mesh.test")
local comb = require("@wallpaper/honeycomb/comb")

local COLORS = { "#a03020", "#2040c0", "#208040", "#707070" }

local function collection(count)
    local papers = {}
    for i = 1, count do
        papers[i] = {
            name = "Lake " .. i, path = "/walls/" .. i .. ".jpg", panorama = "", thumbnail = "",
            color = COLORS[(i - 1) % #COLORS + 1],
        }
    end
    return papers
end

local function mount(h, count, current)
    local opts = {}
    opts.width = 1920
    opts.output = { width = 1920, height = 1080 }
    opts.services = { ["mesh.wallpapers"] = { available = true, directory = "/walls", wallpapers = collection(count) } }
    opts.settings = { shell = { render = { backdrop = { image = current or "/walls/1.jpg" } } } }
    local ui = h.mount(opts)
    h.advance(900)
    return ui
end

local function names(ui)
    local list = {}
    for _, tile in ui:all({ class = "hc-pick" }) do list[#list + 1] = tile.attrs.title end
    return list
end

local function chosen(ui)
    local paths = {}
    for _, call in ui:calls("mesh.theme") do paths[#paths + 1] = call.args.path end
    return paths
end

test("neighbouring tiles keep one gap and every other column steps half a tile", function(h)
    local place = comb.arrange(200, 1920, 1080, 6)
    h.expect(place.column).equals(6)
    local gap = place.pitch_y - place.tile_h
    -- Distance between the slanted sides of two neighbouring columns.
    local across = (place.pitch_x - 0.75 * place.tile_w) * math.sqrt(3) / 2 + place.pitch_y / 4 - place.tile_h / 4
    h.expect(math.abs(across - gap) < 1.5).equals(true)
    h.expect(comb.row_top(place, 1, 0) - comb.row_top(place, 0, 0)).equals(place.pitch_y / 2)
    h.expect(comb.row_top(place, 0, 0) < 0).equals(true)
end)

test("a handful of pictures form a centred comb that stays on the screen", function(h)
    for count = 1, 60 do
        local place = comb.arrange(count, 1366, 768, 6)
        local last = place.left + (place.columns - 1) * place.pitch_x + place.tile_w
        h.expect(place.columns * place.column >= count).equals(true)
        if place.column < 6 then
            h.expect(last <= 1366).equals(true)
            h.expect(place.top >= 0).equals(true)
            h.expect(math.abs(place.left - (1366 - last)) <= 1).equals(true)
        end
    end
end)

test("average colours fall into the family their swatch shows", function(h)
    for _, family in comb.FAMILIES do h.expect(comb.family(family.swatch)).equals(family.id) end
    h.expect(comb.family("#282d3a")).equals("grey")
    h.expect(comb.family("")).equals(nil)
end)

test("a click applies the picture and closes the picker", function(h)
    local ui = mount(h, 12)
    ui:find({ class = "hc-pick", name = "Use Lake 5 as wallpaper" }):click()
    h.expect(chosen(ui)).equals({ "/walls/5.jpg" })
    h.expect(ui:surface_requests("hide")).count(1)
end)

test("a corner between tiles belongs to the desktop, not to the tile's box", function(h)
    local ui = mount(h, 1)
    local box = ui:find({ class = "hc-tile" }).rect
    ui:tap(box.x + 6, box.y + 6)
    h.expect(chosen(ui)).equals({})
    h.expect(ui:surface_requests("hide")).count(1)
end)

test("typing filters by name and Enter applies the first match", function(h)
    local ui = mount(h, 30)
    ui:type("lake 2")
    h.advance(400)
    h.expect(names(ui)[1]).equals("Lake 2")
    h.expect(#names(ui)).equals(11)
    ui:press("ArrowDown")
    ui:press("Enter")
    h.expect(chosen(ui)).equals({ "/walls/20.jpg" })
end)

test("arrow keys walk the comb from the wallpaper in use", function(h)
    local ui = mount(h, 60, "/walls/8.jpg")
    local column = comb.arrange(60, 1920, 1080, 6).column
    ui:press("ArrowRight")
    ui:press("ArrowRight")
    ui:press("ArrowDown")
    ui:press("Enter")
    h.expect(chosen(ui)).equals({ "/walls/" .. (8 + column + 1) .. ".jpg" })
end)

test("a colour swatch narrows the comb and a second press shows everything", function(h)
    local ui = mount(h, 12)
    ui:find({ class = "hc-swatch", name = "Blue · 3" }):click()
    h.advance(400)
    h.expect(ui:diagnostics()).equals({})
    h.expect(names(ui)).equals({ "Lake 2", "Lake 6", "Lake 10" })
    ui:find({ class = "hc-swatch", name = "Blue · 3" }):click()
    h.advance(400)
    h.expect(#names(ui)).equals(12)
    ui:type("sea")
    h.advance(1200)
    h.expect(ui:find({ class = "hc-notice-text" }).text).equals("No wallpaper matches these filters")
    ui:find({ class = "hc-reset" }):click()
    h.advance(400)
    h.expect(#names(ui)).equals(12)
end)

test("the drawn columns stand where the layout puts them, and it opens on the current one", function(h)
    local ui = mount(h, 300, "/walls/150.jpg")
    local place = comb.arrange(300, 1920, 1080, 6)
    local tiles = ui:all({ class = "hc-tile" })
    h.expect(tiles[7].rect.x - tiles[1].rect.x).equals(place.pitch_x)
    local at = ui:find({ class = "hc-tile-current" }).rect
    h.expect(math.abs(at.x + at.width / 2 - 960)).below(2)
end)

test("quick page steps leave the chosen tile in full view", function(h)
    local ui = mount(h, 300)
    local function in_view()
        local at = ui:find({ class = "hc-tile-cursor" }).rect
        h.expect(at.x).above(0)
        h.expect(at.x + at.width).below(1920)
    end
    for _, keys in { { "PageDown", "PageDown", "PageDown" }, { "PageUp", "PageUp" }, { "ArrowRight", "ArrowRight", "PageDown" } } do
        for _, key in keys do
            ui:press(key)
            h.advance(120)
        end
        h.advance(900)
        in_view()
    end
end)

test("a press between the toolbar's hexagons leaves the picker open", function(h)
    local ui = mount(h, 12)
    local first, second = ui:all({ class = "hc-chip" })[1].rect, ui:all({ class = "hc-swatch" })[6].rect
    ui:tap(first.x + 1, first.y + 1)
    ui:tap(first.x + first.width + 1, first.y + 1)
    ui:tap(second.x + 1, second.y + 1)
    h.advance(200)
    h.expect(ui:surface_requests("hide")).count(0)
    h.expect(chosen(ui)).equals({})
end)

test("favourites survive a restart and can be shown alone", function(h)
    local ui = mount(h, 8)
    ui:find({ class = "hc-heart", name = "Add Lake 3 to favourites" }):click()
    h.expect(chosen(ui)).equals({})
    h.advance(100)
    ui = h.remount()
    h.advance(900)
    ui:find({ class = "hc-chip", name = "Favourites · 1" }):click()
    h.advance(400)
    h.expect(names(ui)).equals({ "Lake 3" })
end)

test("random never picks the wallpaper in use and keeps the picker open", function(h)
    local ui = mount(h, 2)
    ui:find({ class = "hc-chip", name = "Random wallpaper" }):click()
    h.expect(chosen(ui)).equals({ "/walls/2.jpg" })
    h.expect(ui:surface_requests("hide")).count(0)
end)

test("the wheel moves a long comb sideways", function(h)
    local ui = mount(h, 200)
    local before = ui:all({ class = "hc-tile" })[1].rect.x
    ui:wheel(900, 500, -15)
    h.advance(400)
    h.expect(ui:all({ class = "hc-tile" })[1].rect.x < before).equals(true)
end)

test("closing clears the filters for the next time", function(h)
    local ui = mount(h, 12)
    ui:type("lake 5")
    h.advance(300)
    h.expect(#names(ui)).equals(1)
    ui:press("Escape")
    h.expect(ui:surface_requests("hide")).count(1)
    ui:hide()
    h.advance(700)
    ui:show()
    h.advance(900)
    h.expect(#names(ui)).equals(12)
end)

test("a tile without a thumbnail is plain, and shows the file when none can be made", function(h)
    local ui = mount(h, 3)
    h.expect(#ui:all({ class = "hc-picture" })).equals(0)
    h.advance(6000)
    h.expect(ui:all({ class = "hc-picture" })[1].attrs.src).equals("/walls/1.jpg")
end)

test("previews and colours that arrive later reach the comb", function(h)
    local papers = collection(200)
    for _, paper in papers do paper.color = "" end
    local ui = mount(h, 1)
    h.service("mesh.wallpapers", { wallpapers = papers })
    h.advance(300)
    h.expect(#ui:all({ class = "hc-swatch", name = "Blue · 0" })).equals(1)
    for index, paper in collection(200) do
        papers[index].color, papers[index].thumbnail = paper.color, "/thumbs/" .. index .. ".jpg"
    end
    h.service("mesh.wallpapers", { wallpapers = papers })
    h.advance(300)
    h.expect(#ui:all({ class = "hc-swatch", name = "Blue · 50" })).equals(1)
    h.expect(ui:all({ class = "hc-picture" })[1].attrs.src).equals("/thumbs/1.jpg")
end)

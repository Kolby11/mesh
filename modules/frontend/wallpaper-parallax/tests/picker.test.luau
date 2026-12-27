local test = require("mesh.test")

local WALLPAPERS = "mesh.wallpapers"

local function collection(count)
    local papers = {}
    for i = 1, count do
        papers[i] = {
            name = "Lake " .. i, path = "/walls/" .. i .. ".jpg",
            panorama = "/previews/" .. i .. ".jpg", color = "#443377", thumbnail = "",
        }
    end
    return papers
end

local function mount(h, count, options)
    local opts = options or {}
    opts.services = { [WALLPAPERS] = { available = true, directory = "/walls", wallpapers = collection(count) } }
    return h.mount(opts)
end

local function caption(ui)
    return ui:find({ class = "caption-text" }).text
end

test("the strip opens on the selected file and wraps by the configured page size", function(h)
    local ui = mount(h, 11, {
        props = { side_cards = 1 },
        settings = { shell = { render = { backdrop = { image = "/walls/11.jpg" } } } },
    })
    h.expect(caption(ui)).equals("Lake 11")
    h.expect(ui:find({ class = "card-selected" }).pressed).equals(true)
    ui:press("ArrowRight")
    h.expect(caption(ui)).equals("Lake 1")
    ui:press("PageUp")
    h.expect(caption(ui)).equals("Lake 9")
    ui:press("PageDown")
    h.expect(caption(ui)).equals("Lake 1")
    h.expect(ui:calls("mesh.theme")).count(0)
end)

test("selecting a side card previews it and applying uses its original image", function(h)
    local ui = mount(h, 9)
    ui:find({ role = "button", name = "Use Lake 2 as wallpaper" }):click()
    h.expect(caption(ui)).equals("Lake 2")
    h.expect(ui:calls("mesh.theme")).count(0)
    ui:find({ class = "card-selected" }):click()
    h.expect(ui:calls("mesh.theme")[1].args.path).equals("/walls/2.jpg")
    h.expect(ui:surface_requests("hide")[1].surface).equals("@mesh/wallpaper-parallax")
end)

test("a single wallpaper can be applied without closing the picker", function(h)
    local ui = mount(h, 1, { props = { close_on_apply = false } })
    ui:press("ArrowLeft")
    ui:press("Space")
    h.expect(ui:calls("mesh.theme")).count(1)
    h.expect(ui:calls("mesh.theme")[1].args.path).equals("/walls/1.jpg")
    h.expect(ui:surface_requests("hide")).count(0)
    ui:press("Escape")
    h.expect(ui:surface_requests("hide")).count(1)
end)

test("rapid navigation settles to a bounded strip and keeps its choice across rescans", function(h)
    local ui = mount(h, 25)
    for _ = 1, 53 do ui:press("ArrowRight") end
    h.advance(650)
    h.expect(caption(ui)).equals("Lake 4")
    h.expect(#ui:all({ class = "card", hidden = true })).below(10)
    local refreshed = collection(25)
    table.remove(refreshed, 1)
    h.service(WALLPAPERS, { wallpapers = refreshed })
    h.expect(caption(ui)).equals("Lake 4")
    ui:press("Enter")
    h.expect(ui:calls("mesh.theme")[1].args.path).equals("/walls/4.jpg")
end)

test("a provider outage hides old images and recovers to an empty folder in Slovak", function(h)
    local ui = mount(h, 8, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.service(WALLPAPERS, { available = false })
    h.expect(caption(ui)).equals("Priečinok s tapetami sa nedá prečítať")
    ui:press("Enter")
    h.expect(ui:calls("mesh.theme")).count(0)
    h.service(WALLPAPERS, { available = true, wallpapers = {} })
    h.expect(caption(ui)).equals("V /walls nie sú žiadne obrázky")
    h.service(WALLPAPERS, { wallpapers = collection(1) })
    h.expect(caption(ui)).equals("Lake 1")
end)

test("a portrait output keeps the preview, filename and close target accessible", function(h)
    local ui = mount(h, 12, { output = { width = 390, height = 844 }, scale = 1.25 })
    h.advance(650)
    local stage = ui:find({ class = "stage" }).rect
    local caption = ui:find({ class = "caption-text" }).rect
    h.expect(stage.x).above(0)
    h.expect(stage.x + stage.width).below(391)
    h.expect(caption.x).above(0)
    h.expect(caption.x + caption.width).below(391)
    ui:find({ role = "button", name = "Next wallpaper" }):tap()
    h.expect(ui:find({ class = "caption-text" }).text).equals("Lake 2")
    ui:tap(16, 790)
    h.expect(ui:surface_requests("hide")).count(1)
end)

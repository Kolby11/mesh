local test = require("mesh.test")

local function sample_wallpapers(count)
    local list = {}
    for i = 1, count do
        local name = string.format("Wall %02d", i)
        local path = string.format("/walls/wall-%02d.jpg", i)
        list[i] = { path = path, name = name, thumbnail = path }
    end
    return { available = true, directory = "/walls", wallpapers = list }
end

local function open_wallpapers(h, count, current)
    local ui = h.mount({
        width = 1366,
        output = { width = 1366, height = 768 },
        theme = "@themes/onyx",
        services = {
            ["mesh.wallpapers"] = sample_wallpapers(count),
            ["mesh.theme"] = { backdrop_image = current or "/walls/wall-01.jpg" },
        },
    })
    h.advance(600)
    ui:find({ name = "Show all panels" }):click()
    h.advance(500)
    ui:find({ class = "st-tab", name = "Wallpaper" }):click()
    h.advance(900)
    return ui
end

local function bottom(rect)
    return rect.y + rect.height
end

test("Wallpaper grid keeps border/focus clearance, fits row count tightly, and navigates with 2D arrows", function(h)
    local ui = open_wallpapers(h, 6, "/walls/wall-01.jpg")
    local scroll = ui:find({ class = "wp-list" }).rect
    local island = ui:find({ class = "island" }).rect
    local thumbs = ui:all({ class = "wp-thumb" })
    h.expect(thumbs).count(6)

    -- Top and left items keep 6 px clearance inside the scroll clip so borders,
    -- focus rings and hover scale(1.03) are never clipped off, and left/right
    -- panel insets match to the pixel.
    h.expect(thumbs[1].rect.y - scroll.y).above(5)
    h.expect(thumbs[1].rect.x - scroll.x).above(5)
    local left_pad = thumbs[1].rect.x - island.x
    local right_pad = (island.x + island.width) - (thumbs[4].rect.x + thumbs[4].rect.width)
    h.expect(math.abs(left_pad - right_pad)).below(2)

    -- Four columns on row 1, two items on row 2, and tight bottom fit with no
    -- empty gap underneath row 2.
    h.expect(thumbs[4].rect.y).equals(thumbs[1].rect.y)
    h.expect(thumbs[5].rect.y).above(thumbs[1].rect.y + 130)
    h.expect(island.y + island.height - bottom(thumbs[5].rect)).below(30)

    -- Initial focus lands on the active wallpaper so arrow keys work immediately.
    h.expect(thumbs[1].focused).equals(true)

    ui:press("ArrowRight")
    h.advance(50)
    h.expect(ui:all({ class = "wp-thumb" })[2].focused).equals(true)

    -- ArrowDown steps down one 4-column row (from index 2 to index 6, clamped to 6).
    ui:press("ArrowDown")
    h.advance(50)
    h.expect(ui:all({ class = "wp-thumb" })[6].focused).equals(true)

    ui:press("ArrowLeft")
    h.advance(50)
    h.expect(ui:all({ class = "wp-thumb" })[5].focused).equals(true)

    ui:press("ArrowUp")
    h.advance(50)
    h.expect(ui:all({ class = "wp-thumb" })[1].focused).equals(true)

    ui:press("ArrowRight")
    h.advance(50)
    ui:press("Enter")
    h.advance(50)
    local calls = ui:calls("mesh.theme")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_backdrop_image")
    h.expect(calls[1].args.path).equals("/walls/wall-02.jpg")
    h.expect(ui:diagnostics()).count(0)
end)

test("Wallpaper panel shrinks tightly for a single row of wallpapers", function(h)
    local ui = open_wallpapers(h, 3, "/walls/wall-02.jpg")
    local island = ui:find({ class = "island" }).rect
    local thumbs = ui:all({ class = "wp-thumb" })
    h.expect(thumbs).count(3)
    h.expect(thumbs[2].focused).equals(true)
    h.expect(island.y + island.height - bottom(thumbs[1].rect)).below(30)
    h.expect(ui:diagnostics()).count(0)
end)

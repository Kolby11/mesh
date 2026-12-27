local test = require("mesh.test")

local WALLPAPERS = "mesh.wallpapers"

local function items(names)
    local result = {}
    for _, name in ipairs(names) do
        table.insert(result, { name = name, path = "/walls/" .. name .. ".jpg", color = "#334455", thumbnail = "" })
    end
    return result
end

local function mount(h, names, options)
    local opts = options or {}
    opts.services = { [WALLPAPERS] = { available = true, directory = "/walls", wallpapers = items(names) } }
    return h.mount(opts)
end

local function selection(ui)
    return ui:find({ class = "focused-name" }).text
end

test("the current wallpaper starts selected and keyboard browsing wraps", function(h)
    local ui = mount(h, { "Dawn", "Moon", "Sun" }, {
        settings = { shell = { render = { backdrop = { image = "/walls/Moon.jpg" } } } },
    })
    h.expect(selection(ui)).equals("Moon")
    h.expect(ui:find({ class = "apply" }).disabled).equals(true)
    h.expect(ui:find({ class = "card-focused" }).pressed).equals(true)
    ui:press("ArrowLeft")
    ui:press("ArrowLeft")
    h.expect(selection(ui)).equals("Sun")
    h.expect(ui:find({ class = "apply" }).disabled).equals(false)
    h.expect(ui:calls("mesh.theme")).count(0)
    ui:press("Enter")
    local request = ui:calls("mesh.theme")[1]
    h.expect(request.method).equals("set_backdrop_image")
    h.expect(request.args.path).equals("/walls/Sun.jpg")
    h.expect(ui:surface_requests("hide")).count(0)
end)

test("a folder rescan preserves the selected path when earlier files appear", function(h)
    local ui = mount(h, { "Dawn", "Moon", "Sun" })
    ui:find({ class = "card", name = "Use Moon as wallpaper" }):click()
    h.expect(selection(ui)).equals("Moon")
    h.service(WALLPAPERS, { wallpapers = items({ "Cloud", "Dawn", "Moon", "Sun" }) })
    h.expect(selection(ui)).equals("Moon")
    ui:find({ class = "card-focused" }):click()
    h.expect(ui:calls("mesh.theme")[1].args.path).equals("/walls/Moon.jpg")
end)

test("the colour strip applies directly and hides inaccessible empty card slots", function(h)
    local ui = mount(h, { "Dawn", "Moon" })
    h.expect(ui:all({ class = "card" })).count(2)
    ui:find({ class = "swatch", name = "Moon" }):tap()
    h.expect(ui:calls("mesh.theme")[1].args.path).equals("/walls/Moon.jpg")
    h.expect(selection(ui)).equals("Moon")
end)

test("a disconnected folder drops stale choices and can be refreshed in Slovak", function(h)
    local ui = mount(h, { "Moon" }, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.service(WALLPAPERS, { available = false })
    h.expect(ui:text()).contains("Priečinok s tapetami sa nedá prečítať")
    h.expect(ui:query({ class = "apply" })).missing()
    ui:press("Enter")
    h.expect(ui:calls("mesh.theme")).count(0)
    ui:find({ role = "button", name = "Hľadať nové tapety" }):click()
    h.expect(ui:calls(WALLPAPERS)[1].method).equals("refresh")
    h.service(WALLPAPERS, { available = true, wallpapers = {} })
    h.expect(ui:text()).contains("V /walls nie sú žiadne obrázky")
    ui:press("Escape")
    h.expect(ui:surface_requests("hide")[1].surface).equals("@mesh/glass-wallpapers")
end)

for _, width in ipairs({ 390, 768, 1366 }) do
    test("the carousel controls fit a " .. width .. " px output", function(h)
        local ui = mount(h, { "Cloud", "Dawn", "Forest", "Moon", "River", "Sun" }, {
            output = { width = width, height = 768 }, scale = 1.25,
        })
        h.advance(500)
        local picker = ui:find({ class = "picker" }).rect
        h.expect(picker.x).above(-1)
        h.expect(picker.x + picker.width).below(width + 1)
        local next = ui:find({ class = "arrow-next" })
        h.expect(next.rect.x + next.rect.width).below(width + 1)
        next:tap()
        h.expect(selection(ui)).equals("Dawn")
    end)
end

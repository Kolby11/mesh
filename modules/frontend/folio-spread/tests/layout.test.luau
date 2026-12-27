local test = require("mesh.test")

test("the Slovak dateline uses the month in the genitive", function(h)
    local ui = h.mount({ width = 1366, settings = { shell = { i18n = { locale = "sk" } } } })
    local months = { "januára", "februára", "marca", "apríla", "mája", "júna",
        "júla", "augusta", "septembra", "októbra", "novembra", "decembra" }
    local now = h.now()
    local date = tostring(tonumber(os.date("%d", now))) .. ". " .. months[tonumber(os.date("%m", now))]
    h.expect(ui:find({ class = "folio-date" }).text).contains(date)
end)

test("an unbroken track title is bounded and keeps its full tooltip", function(h)
    local title = string.rep("Červená", 40)
    local ui = h.mount({ width = 1366, theme = "@mesh/gruvbox-folio", services = {
        ["mesh.media"] = { title = title, artist = "Marta", player = "mpv", playback_state = "playing" },
    } })
    local track = ui:find({ class = "folio-track" })
    h.expect(track.attrs.title).equals(title)
    h.expect(track.rect.height <= 3 * 60 * 1.2 + 1).truthy()
    h.expect(track.rect.width <= ui:find({ class = "folio-quote-block" }).rect.width).truthy()
end)

for _, height in { 920, 921 } do
    test("the folio background fits a " .. height .. "px display", function(h)
        local ui = h.mount({ output = { width = 1920, height = height }, theme = "@mesh/gruvbox-folio" })
        h.expect(ui:find({ class = "folio" }).rect.height).equals(height)
        h.expect(ui:find({ class = "folio-quote-mark", hidden = true }).rect.height).equals(height <= 920 and 88 or 120)
        h.expect(ui:diagnostics()).count(0)
    end)
end

for _, width in {1280, 1366, 1600, 1920} do
    test("masthead fits at " .. width, function(h)
        local ui = h.mount({ width = width, output = { width = width, height = 768 }, theme = "@mesh/gruvbox-folio" })
        h.advance(200)
        h.expect(ui:diagnostics()).count(0)
        local clock = ui:find({ class = "folio-clock" }).rect
        local date = ui:find({ class = "folio-masthead-side" }).rect
        h.expect(clock.x + clock.width <= date.x).equals(true)
        local visible = 0
        for _, weather in ui:all({ class = "folio-weather" }) do
            if weather.visible then
                visible += 1
                local masthead = ui:find({ class = "folio-masthead" }).rect
                h.expect(weather.rect.x + weather.rect.width <= masthead.x + masthead.width).equals(true)
                h.expect(date.x + date.width <= weather.rect.x).equals(true)
            end
        end
        h.expect(visible).equals(1)
        local attribution = ui:find({ class = "folio-attribution" }).rect
        h.expect(attribution.y + attribution.height <= 768 - 64).equals(true)
    end)
end

test("the contents page has nothing to scroll while the archive is closed", function(h)
    local apps = {}
    for index = 1, 7 do
        apps[index] = { id = "app" .. index, name = "App " .. index, icon = "", pinned = false, running = false, focused = false, windows = 0 }
    end
    local ui = h.mount({ width = 1920, output = { width = 1920, height = 1080 }, theme = "@mesh/gruvbox-folio", services = { ["mesh.apps"] = { installed = apps, apps = apps } } })
    h.advance(600)
    local before = ui:all({ class = "folio-entry" })[1].rect.y
    ui:find({ class = "folio-contents" }):wheel(-5)
    h.advance(400)
    h.expect(ui:all({ class = "folio-entry" })[1].rect.y).equals(before)
    ui:find({ class = "folio-archive" }):tap()
    h.advance(400)
    h.expect(ui:popups()).count(1)
    h.expect(ui:diagnostics()).count(0)
end)

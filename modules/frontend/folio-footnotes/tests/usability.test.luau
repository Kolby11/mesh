local test = require("mesh.test")

local function wm(last)
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 1 }, { id = last or 3, name = "", windows = 1 } },
        },
    }
end

test("a page number is announced as its workspace", function(h)
    local ui = h.mount({ width = 1366, services = wm() })
    h.expect(ui:query({ role = "button", name = "Page 2" })).exists()
end)

test("the volume note is disabled without an audio service", function(h)
    local ui = h.mount({ width = 1366 })
    h.expect(ui:find({ role = "button", name = "VOLUME UNAVAILABLE" }).disabled).equals(true)
    local live = h.mount({ width = 1366, services = { ["mesh.audio"] = { percent = 40, muted = false } } })
    h.expect(live:find({ role = "button", name = "VOLUME 40%" }).disabled).equals(false)
end)

local GIB = 1024 * 1024 * 1024

local function crowded(width, locale)
    local pages, letters = {}, {}
    for id = 1, 10 do pages[id] = { id = id, name = "", windows = id % 2 } end
    for id = 1, 3 do letters[id] = { id = id, app_name = "Post", summary = "Letter " .. id, body = "", timestamp = 0 } end
    return {
        width = width,
        output = { width = width, height = 800 },
        settings = { shell = { i18n = { locale = locale } } },
        services = {
            ["mesh.wm"] = { available = true, active_workspace = 3, workspaces = pages },
            ["mesh.power"] = { available = true, level = 100, charging = true },
            ["mesh.audio"] = { available = true, percent = 100, muted = false },
            ["mesh.network"] = { available = true, connectivity = "full", kind = "wifi", wifi_enabled = true, ssid = "A-network-name-longer-than-its-note", signal = 80 },
            ["mesh.notifications"] = { available = true, notifications = letters, dnd = true },
            ["mesh.system"] = { memory_used = 12 * GIB, memory_total = 16 * GIB },
        },
    }
end

for _, width in { 380, 600, 800, 1000, 1211, 1280, 1366, 1561, 1701, 1901, 1920, 2560 } do
    for _, locale in { "en", "sk" } do
        test("every note, page and key has its own place on a " .. width .. " px sheet in " .. locale, function(h)
            local ui = h.mount(crowded(width, locale))
            h.advance(600)
            local boxes = {}
            for _, class in { "fn-note", "fn-page", "fn-index", "fn-running", "fn-key", "fn-switcher" } do
                for _, element in ui:all({ class = class }) do
                    if element.visible and element.surface == nil then boxes[#boxes + 1] = element end
                end
            end
            h.expect(#boxes).above(15)
            for index, element in boxes do
                local rect = element.rect
                h.expect(rect.x >= 0 and rect.x + rect.width <= width).equals(true)
                for other = index + 1, #boxes do
                    local with = boxes[other].rect
                    local apart = rect.x + rect.width <= with.x or with.x + with.width <= rect.x
                        or rect.y + rect.height <= with.y or with.y + with.height <= rect.y
                    h.expect(apart).equals(true)
                end
            end
            h.expect(ui:all({ class = "fn-page" })[1].rect.width).above(23)
            h.expect(ui:diagnostics()).count(0)
        end)
    end
end

test("the page numbers sit in the middle of a sheet with room for both sides", function(h)
    local options = crowded(2560, "en")
    local ui = h.mount(options)
    h.advance(600)
    local pages = ui:find({ class = "fn-pages" }).rect
    h.expect(math.abs(pages.x + pages.width / 2 - 1280) <= 1).equals(true)
    h.expect(ui:find({ class = "fn-notes" }).rect.height).equals(44)
end)

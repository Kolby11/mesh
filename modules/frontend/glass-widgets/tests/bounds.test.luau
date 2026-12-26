local test = require("mesh.test")

local SPACE = { top = 70, bottom = 138 }

local function cards(ui)
    local found = {}
    for _, el in ui:all({ class = "widget-card" }) do found[#found + 1] = el.rect end
    return found
end

local function expect_visible(h, ui, width, height)
    local rects = cards(ui)
    for index, rect in rects do
        h.expect(rect.x).above(-1)
        h.expect(rect.y).above(-1)
        h.expect(rect.x + rect.width).below(width + 1)
        h.expect(rect.y + rect.height).below(height - SPACE.top - SPACE.bottom + 1)
        for other = index + 1, #rects do
            local b = rects[other]
            local apart = rect.x + rect.width <= b.x or b.x + b.width <= rect.x
                or rect.y + rect.height <= b.y or b.y + b.height <= rect.y
            h.expect(apart).truthy()
        end
    end
    return rects
end

-- Fills a large output's lower half, then shows the same board on smaller ones.
test("widgets placed on a large output stay visible on a smaller one", function(h)
    local large = { output = { width = 2880, height = 1800 }, safe_area = SPACE }
    local ui = h.mount(large)
    h.advance(300)
    ui:all({ class = "widget-edit" })[1]:click()
    h.advance(300)
    for _, name in { "Clock", "Notes", "Computer stats" } do
        ui:find({ name = "Add " .. name }):click()
        h.advance(100)
    end
    for _, el in ui:all({ class = "edit-grip" }) do
        for _ = 1, 160 do el:press("Down") end
    end
    ui:find({ class = "library-done" }):click()
    h.advance(300)
    local before = expect_visible(h, ui, 2880, 1800)
    h.expect(#before).equals(5)

    for _, size in { { 2304, 1440 }, { 1920, 1200 } } do
        local small = h.remount({ output = { width = size[1], height = size[2] }, safe_area = SPACE })
        h.advance(300)
        h.expect(#expect_visible(h, small, size[1], size[2])).equals(5)
    end

    local restored = h.remount(large)
    h.advance(300)
    h.expect(cards(restored)).equals(before)
end)

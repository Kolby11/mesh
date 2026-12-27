local test = require("mesh.test")

local function mount(h)
    local ui = h.mount({ fixture = "options.mesh" })
    h.advance(500)
    return ui
end

test("the three menu targets follow the arc without overlapping", function(h)
    local ui = mount(h)
    local menu = ui:find({ role = "menu", name = "Jazyk" }).rect
    local items = ui:all({ role = "menuitemradio" })
    h.expect(items).count(3)
    h.expect(items[1].rect.y).equals(items[3].rect.y)
    h.expect(items[2].rect.y > items[1].rect.y).truthy()
    for i, item in items do
        local rect = item.rect
        h.expect(rect.x >= menu.x and rect.x + rect.width <= menu.x + menu.width).truthy()
        h.expect(rect.y >= menu.y and rect.y + rect.height <= menu.y + menu.height).truthy()
        if i > 1 then
            local prev = items[i - 1].rect
            h.expect(prev.x + prev.width < rect.x).truthy()
        end
    end
    h.expect(ui:diagnostics()).count(0)
end)

test("abbreviations have full language names and pointer and keyboard move one checkmark", function(h)
    local ui = mount(h)
    local function expectSelected(index, locale)
        local items = ui:all({ role = "menuitemradio" })
        h.expect(items).count(3)
        for i, item in items do
            h.expect(item.checked).equals(i == index)
        end
        h.expect(ui:find({ class = "picked" }).text).equals(locale)
    end
    expectSelected(2, "en")
    ui:find({ role = "menuitemradio", name = "Slovenčina" }):tap()
    expectSelected(1, "sk")
    ui:find({ role = "menuitemradio", name = "Français" }):press("Enter")
    expectSelected(3, "fr")
    h.expect(ui:accessibility_issues({ keyboard = true })).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("scrolling a gap rotates in either direction and replays consecutive arrivals", function(h)
    local ui = mount(h)
    local rect = ui:all({ role = "menuitemradio" })[1].rect
    local function scroll(step, token, phase, arrivingName)
        ui:wheel(rect.x + rect.width + 1, rect.y + 20, step)
        h.expect(ui:find({ class = "direction" }).text).equals(token)
        local arriving = ui:find({ class = "bubble-option-arriving-" .. phase })
        h.expect(arriving.attrs["aria-label"]).equals(arrivingName)
    end
    scroll(1, "next-1", "b", "Italiano")
    scroll(1, "next-2", "a", "Slovenčina")
    scroll(-1, "prev-3", "b", "English")
    h.expect(ui:find({ class = "picked" }).text).equals("en")
    h.expect(ui:diagnostics()).count(0)
end)

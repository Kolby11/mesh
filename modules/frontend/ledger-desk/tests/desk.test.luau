local test = require("mesh.test")

local function mount(h, side)
    local settings = side and { shell = { layout = { dock_side = side } } } or nil
    local ui = h.mount({ output = { width = 1920, height = 1080 }, width = 1920, settings = settings })
    h.advance(200)
    h.expect(ui:diagnostics()).count(0)
    return ui
end

test("the emblem sits right of a ledger on the left edge", function(h)
    local ui = mount(h)
    local emblem = ui:find({ class = "desk-emblem", hidden = true }).rect
    h.expect(emblem.x).above(960)
    h.expect(emblem.x + emblem.width).below(1920 - 280)
    h.expect(ui:find({ class = "desk-emblem-title", hidden = true }).attrs.content).equals("LEDGER")
end)

test("the desk mirrors when the dock side is right", function(h)
    local ui = mount(h, "right")
    local emblem = ui:find({ class = "desk-emblem", hidden = true }).rect
    h.expect(emblem.x).equals(320)
    h.expect(emblem.x + emblem.width).below(960)
    local pad = ui:find({ class = "desk-pad", hidden = true }).rect
    h.expect(pad.x).equals(90)
    h.expect(pad.x + pad.width).equals(1920 - 150)
    for _, corner in ui:all({ class = "desk-corner", hidden = true }) do
        h.expect(corner.rect.x).equals(90)
    end
end)

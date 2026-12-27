local test = require("mesh.test")
local commands = require("@mesh/drawing/commands")

local function rect(id)
    return { id = id, kind = "rect", x = -2, y = 10, width = 32, height = 16 }
end

local function rejects(input, reason)
    local ok, err = pcall(commands.prepare, input)
    assert(not ok, "unexpectedly accepted invalid drawing")
    assert(string.find(err, reason, 1, true), err)
end

test("prepared commands keep named hits separate from inert nested art", function(h)
    local button = rect("open")
    local icon = { kind = "icon", id = "open", name = "go-next", width = 20, height = 14 }
    button.label = "Otvoriť"
    button.art = { icon }
    local prepared = commands.prepare({ button })
    local result = prepared[1]
    h.expect(result.label).equals("Otvoriť")
    h.expect(result.d).equals("M0 0H100V100H0Z")
    h.expect(result.style).contains("left: -2.000000px")
    h.expect(result.art[1].icon_size).equals(14)
    h.expect(result.art[1].label).equals("")
    icon.name = "go-up"
    h.expect(result.art[1].name).equals("go-next")
    icon.label = "Nested action"
    rejects({ button }, "regions require")
end)

test("the command budget includes each region's decoration", function(h)
    local parent = rect("button")
    parent.art = {}
    for i = 1, 255 do
        parent.art[i] = rect(tostring(i))
    end
    h.expect(commands.prepare({ parent })[1].art).count(255)
    rejects({ parent, rect("extra") }, "command limit")
    local nested = rect("child")
    nested.art = { rect("grandchild") }
    parent.art = { nested }
    rejects({ parent }, "art requires")
end)

test("duplicate keys, sparse commands, malformed paths and invalid dimensions are rejected", function()
    rejects({ rect("same"), rect("same") }, "unique and nonempty")
    rejects({ [1] = rect("a"), [3] = rect("b") }, "dense array")
    local path = rect("curve")
    path.kind = "path"
    rejects({ path }, "path data")
    path.d = "M 0 0 H 100"
    path.fill_rule = "other"
    rejects({ path }, "fill rule")
    for _, width in { 0, -2, math.huge, 0 / 0, 16385 } do
        local item = rect("invalid")
        item.width = width
        rejects({ item }, "within bounds")
    end
end)

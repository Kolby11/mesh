local test = require("mesh.test")
local arrange = require("@mesh/settings/arrange")

local function owner()
    return {
        { name = "DP-1", x = 6580, y = -373, w = 3840, h = 2160 },
        { name = "DP-2", x = 10420, y = -373, w = 3840, h = 2160 },
        { name = "eDP-2", x = 7108, y = 1865, w = 2880, h = 1800 },
    }
end

test("a drop beside a monitor snaps flush to its edge", function(h)
    local right = arrange.snap(owner(), "eDP-2", 14300, 0, 20)
    h.expect({ right.x, right.y, right.side, right.anchor }).equals({ 14260, -13, "right", "DP-2" })
    local below = arrange.snap(owner(), "eDP-2", 7108, 1900, 20)
    h.expect({ below.x, below.y, below.side }).equals({ 7108, 1787, "below" })
end)

test("tops and lefts align when within the threshold", function(h)
    local aligned = arrange.snap(owner(), "eDP-2", 14260 + 5, -373 + 12, 20)
    h.expect({ aligned.x, aligned.y }).equals({ 14260, -373 })
    local far = arrange.snap(owner(), "eDP-2", 14260, -373 + 60, 20)
    h.expect({ far.x, far.y }).equals({ 14260, -313 })
    local left_aligned = arrange.snap(owner(), "eDP-2", 6580 + 9, 1800, 20)
    h.expect({ left_aligned.x, left_aligned.y }).equals({ 6580, 1787 })
end)

test("a drop on top of a monitor lands on the nearest free edge, never overlapping", function(h)
    local at = arrange.snap(owner(), "eDP-2", 12000, 0, 20)
    h.expect(at.side).differs(nil)
    for _, box in owner() do
        if box.name ~= "eDP-2" then
            local overlap = at.x < box.x + box.w and box.x < at.x + 2880 and at.y < box.y + box.h and box.y < at.y + 1800
            h.expect(overlap).equals(false)
        end
    end
end)

test("monitors never touch only at a corner", function(h)
    local at = arrange.snap(owner(), "eDP-2", 14260, 1787, 0)
    h.expect(at.side).differs(nil)
    local shared = math.min(at.y + 1800, -373 + 2160) - math.max(at.y, -373)
    local shared_below = math.min(at.x + 2880, 14260) - math.max(at.x, 10420)
    h.expect(math.max(shared, shared_below)).above(99)
end)

test("a lone monitor stays put", function(h)
    local at = arrange.snap({ { name = "A", x = 5, y = 7, w = 1920, h = 1080 } }, "A", 900, 900, 20)
    h.expect({ at.x, at.y }).equals({ 5, 7 })
end)

test("layout_with moves one monitor and keeps the rest", function(h)
    local positions = arrange.layout_with(owner(), "eDP-2", { x = 1, y = 2 })
    h.expect(positions).equals({
        { name = "DP-1", x = 6580, y = -373 },
        { name = "DP-2", x = 10420, y = -373 },
        { name = "eDP-2", x = 1, y = 2 },
    })
end)

test("step hops over the neighbour, or below it", function(h)
    local boxes = {
        { name = "A", x = 0, y = 0, w = 1920, h = 1080 },
        { name = "B", x = 1920, y = 0, w = 1920, h = 1080 },
    }
    local over = arrange.step(boxes, "A", "right")
    h.expect({ over.x, over.y, over.side }).equals({ 3840, 0, "right" })
    local below = arrange.step(boxes, "A", "down")
    h.expect(below.y).equals(1080)
    h.expect(arrange.step(boxes, "A", "left")).falsy()
end)

test("extent pads the bounding box", function(h)
    local e = arrange.extent({ { x = 0, y = 0, w = 100, h = 50 } }, 0.5)
    h.expect({ e.x, e.y, e.w, e.h }).equals({ -50, -25, 200, 100 })
end)

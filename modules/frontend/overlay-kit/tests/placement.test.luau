local test = require("mesh.test")
local placement = require("@mesh/overlay-kit/placement")

test("automatic overlays open into their output on all four edges", function(h)
    local expected = {
        top = { anchor = "bottom", gravity = "bottom", x = 0, y = 12 },
        bottom = { anchor = "top", gravity = "top", x = 0, y = -12 },
        left = { anchor = "right", gravity = "right", x = 12, y = 0 },
        right = { anchor = "left", gravity = "left", x = -12, y = 0 },
    }
    for edge, popup in expected do
        h.expect(placement.popup(edge, 12)).equals(popup)
        h.expect(placement.side(edge, "auto-end")).equals(popup.anchor .. "-end")
        h.expect(placement.side(edge, "top")).equals("top")
    end
    h.expect(placement.side("none", "auto", "top")).equals("top")
end)

test("aligned panels grow back across the trigger and mirror their offsets", function(h)
    h.expect(placement.popup("right", 14, "end")).equals({ anchor = "bottom-left", gravity = "top-left", x = -14, y = 0 })
    h.expect(placement.popup("left", 14, "grow-end")).equals({ anchor = "right", gravity = "bottom-right", x = 14, y = 0 })
    h.expect(placement.popup("bottom", 4, "start")).equals({ anchor = "top-left", gravity = "top-right", x = 0, y = -4 })
end)

local test = require("mesh.test")
local strength = require("@mesh/glass-material/strength")
local prefix = "@mesh/glass-material.glass.backdrop."

test("reduced transparency clears every tier, including the flat flare and lens", function(h)
    local reset = {}
    local none = strength(nil, nil, "none")
    local restore = strength(75, nil, reset)
    local omit = strength(nil, 25)
    for _, tier in { "pill", "card", "dock", "panel", "flare", "lens" } do
        h.expect(none[prefix .. tier]).equals("none")
        h.expect(restore[prefix .. tier] == reset).truthy()
        h.expect(omit[prefix .. tier] == nil).truthy()
    end
end)

test("optics follow liquid strength separately from blur", function(h)
    local flat = strength(50, 0)
    h.expect(flat[prefix .. "panel"]).equals("blur(16px) refract(0px 0px)")
    h.expect(flat[prefix .. "lens"]).equals("refract(0px 0px)")
    local curved = strength(0, 100)
    h.expect(curved[prefix .. "lens"]).equals("refract(14px 12px circle) dispersion(2px) reflection(0.7)")
    h.expect(curved[prefix .. "dock"]).equals("blur(0px) refract(22px 22px circle) dispersion(2.5px) reflection(0.7)")
    h.expect(curved[prefix .. "flare"]).equals("blur(0px) refract(0px 1px circle) reflection(0.7)")
end)

test("fractional strengths round consistently without changing previous snapshots", function(h)
    local low = strength(33, 25)
    local high = strength(100, 100)
    h.expect(low[prefix .. "card"]).equals("blur(7.9px) refract(4.5px 4.5px circle) dispersion(0.6px) reflection(0.18)")
    h.expect(high[prefix .. "card"]).equals("blur(24px) refract(18px 18px circle) dispersion(2.5px) reflection(0.7)")
end)

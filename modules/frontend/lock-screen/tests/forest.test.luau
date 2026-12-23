local test = require("mesh.test")
test("Forest keeps the password field and the Caps Lock indicator", function(h)
    local ui = h.mount({width=1280,output={width=1280,height=800},props={forest=true}, theme="@mesh/forest-night",services={
        ["mesh.system"]={available=true,cpu=12,memory_total=100,memory_used=49},
        ["mesh.power"]={available=true,level=96},
    }})
    h.advance(500)
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:find({ref="field"}).visible).equals(true)
    h.expect(ui:text()).contains("Caps Lock")
end)

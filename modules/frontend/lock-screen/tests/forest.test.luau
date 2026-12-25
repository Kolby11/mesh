local test = require("mesh.test")

local function mount(h)
    local ui = h.mount({width=1280,output={width=1280,height=800},props={forest=true}, theme="@mesh/forest-night",services={
        ["mesh.system"]={available=true,cpu=12,memory_total=100,memory_used=49},
        ["mesh.power"]={available=true,level=96},
    }})
    h.advance(500)
    return ui
end

test("Forest keeps the password field and the Caps Lock indicator", function(h)
    local ui = mount(h)
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:find({ref="field"}).visible).equals(true)
    h.expect(ui:text()).contains("caps lock")
    h.expect(ui:text()).contains("off")
    h.expect(ui:text()).contains("49%")
    h.expect(ui:text()).contains("96%")
end)

test("Forest swaps the prompt for one dot per typed character", function(h)
    local ui = mount(h)
    h.expect(ui:find({class="prompt", hidden=true}).attrs.content).equals("Password:")
    h.expect(ui:query({class="submit"})).missing()
    ui:find({ref="field"}):type("héj")
    h.advance(100)
    h.expect(ui:find({class="prompt", hidden=true}).attrs.content).equals("•••")
    h.expect(ui:text()).lacks("héj")
    h.expect(ui:find({class="submit"}).visible).equals(true)
    ui:press("Escape")
    h.advance(100)
    h.expect(ui:find({class="prompt", hidden=true}).attrs.content).equals("Password:")
end)

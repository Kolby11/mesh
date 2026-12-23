local test = require("mesh.test")
for _,variant in {"macshell","anserin","bnsplit","pocket-dots","cyberpunk","rammi","blackbox"} do
    test(variant .. " desktop",function(h)
        local ui = h.mount({width=1280,output={width=1280,height=800},props={variant=variant}})
        h.advance(1100)
        h.expect(ui:diagnostics()).count(0)
        h.expect(ui:find({class="canvas"}).visible).equals(true)
    end)
end
test("Blackbox calculator and menu keep separate button sizes",function(h)
    local ui = h.mount({width=1280,output={width=1280,height=800},props={variant="blackbox"}})
    h.advance(200)
    local calc = ui:find({class="calc"}).rect
    h.expect(calc.x > 600 and calc.x+calc.width < 1280).equals(true)
    h.expect(ui:all({class="command"})[1].rect.width > 150).equals(true)
    for _,key in {"7","×","8","="} do ui:find({role="button",name=key}):tap() end
    h.advance(300)
    h.expect(ui:text()).contains("56")
    h.expect(ui:diagnostics()).count(0)
end)

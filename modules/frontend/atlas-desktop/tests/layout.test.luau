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

test("Blackbox calculator frame holds every key and its menu row lines up",function(h)
    local ui = h.mount({width=1920,output={width=1920,height=1080},props={variant="blackbox"}})
    h.advance(200)
    local calc = ui:find({class="calc"}).rect
    local plus = ui:find({role="button",name="+"}).rect
    h.expect(plus.y+plus.height <= calc.y+calc.height-6).equals(true)
    local rows = ui:all({class="command"})
    local toggle = rows[#rows]
    h.expect(toggle.name).equals("Calculator")
    h.expect(toggle.pressed).truthy()
    local labels = {}
    for _,text in ui:all({tag="text"}) do
        if text.text == "Power" or text.text == "Calculator" then table.insert(labels,text.rect.x) end
    end
    h.expect(labels).count(2)
    h.expect(labels[1]).equals(labels[2])
    toggle:tap()
    h.advance(200)
    h.expect(ui:query({class="calc"})).missing()
end)
test("An idle player names the day without cutting it short",function(h)
    for _,variant in {"macshell","anserin","rammi"} do
        local ui = h.mount({width=1920,output={width=1920,height=1080},props={variant=variant}})
        h.advance(1100)
        local lines = ui:all({class="sub"})
        local day = lines[#lines]
        h.expect(day.text).matches("%d%d%d%d$")
        h.expect(#day.text).below(21)
    end
end)

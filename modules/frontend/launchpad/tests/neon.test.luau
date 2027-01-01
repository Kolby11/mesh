local test = require("mesh.test")

test("Neon Signal keeps the grid and keyboard search",function(h)
    local list = {}
    for i,name in {"Firefox","Files","A program with a long desktop entry name"} do
        list[i] = {id="app"..i,name=name,icon="",running=false,pinned=false,windows=0,focused=false}
    end
    local ui = h.mount({theme="@themes/neon-signal",width=800,output={width=800,height=600},
        services={["mesh.apps"]={installed=list}}})
    h.expect(ui:all({class="tile"})).count(3)
    ui:find({ref="search"}):type("fire")
    h.expect(ui:all({class="tile"})).count(1)
    ui:press("Enter")
    h.expect(ui:calls("mesh.apps")[1].args).equals({id="app1"})
    h.expect(ui:diagnostics()).count(0)
end)

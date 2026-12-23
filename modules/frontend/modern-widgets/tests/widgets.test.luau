local test = require("mesh.test")
test("Local activity, quote and commit chart", function(h)
    local ui = h.mount({width=1920,output={width=1920,height=1080},theme="@mesh/ink",services={
        ["mesh.insights"]={available=true,cards='{"turns":24,"commits":[1,2],"price":"$500","change":"+1%","values":[5,8,2]}'},
    }})
    h.advance(300)
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:all({class="square"})).count(49)
    h.expect(ui:text()).contains("$500")
    h.expect(ui:all({class="segment"})).count(2)
end)

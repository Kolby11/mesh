local test = require("mesh.test")
for _,edition in {"frost","wayhorn","aero"} do
    test(edition.." desktop clock",function(h)
        local desktop = h.mount({width=1280,output={width=1280,height=800},props={view="desktop",edition=edition}})
        h.advance(400)
        h.expect(desktop:all({class="dial"})).count(edition=="wayhorn" and 1 or 0)
        h.expect(desktop:all({class="fr-gadget-time"})).count(edition=="wayhorn" and 0 or 1)
        h.expect(desktop:diagnostics()).count(0)
    end)
end

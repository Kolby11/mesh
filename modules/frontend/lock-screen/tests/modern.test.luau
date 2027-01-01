local test = require("mesh.test")
test("Dark Modern syncs the highlighted line and keeps password input", function(h)
    local ui = h.mount({width=1280,output={width=1280,height=768},props={modern=true},theme="@modern/ink",services={
        ["mesh.media"]={available=true,player="spotify",title="Test",artist="Band",playback_state="paused",position=4,length=182,updated_at=1},
        ["mesh.insights"]={available=true,lyrics='{"title":"Test","artist":"Band","lines":[[1,"Earlier"],[3,"Current"],[6,"Later"]]}'},
    }})
    h.advance(1500)
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:find({ref="field"}).visible).equals(true)
    h.expect(ui:find({class="current"}).text).equals("Current")
    h.expect(ui:text()).contains("3:02")
end)

test("Dark Modern ignores stale lyrics and keeps controls within a laptop display", function(h)
    local ui = h.mount({width=1366,output={width=1366,height=768},props={modern=true},theme="@modern/ink",services={
        ["mesh.media"]={available=true,player="spotify",title="Another track",artist="Band",art_path="/nonexistent/cover.jpg",playback_state="paused",position=4,length=182,updated_at=1},
        ["mesh.insights"]={available=true,lyrics='{"title":"Test","artist":"Band","lines":[[1,"Earlier"]]}'},
    }})
    h.advance(500)
    h.expect(ui:all({class="lyrics"})).count(0)
    h.expect(ui:find({class="transport"}).visible).equals(true)
    local rect = ui:find({ref="field"}).rect
    h.expect(rect.y + rect.height).below(768)
end)

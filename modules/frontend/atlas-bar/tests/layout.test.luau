local test = require("mesh.test")
for _,variant in {"macshell","drift","eidos","anserin","bnsplit","pocket-dots","cyberpunk","rammi","blackbox"} do
    test(variant .. " keeps the profile selector in reach",function(h)
        local ui = h.mount({width=800,props={variant=variant},services={
            ["mesh.media"]={available=true,title="Example",artist="Band",playback_state="playing"},
            ["mesh.wm"]={available=true,active_workspace=3,workspaces={}},
        }})
        h.advance(500)
        for i=1,(variant=="eidos" and 3 or 1) do
            local rect = ui:find({ref="profileButton"}).rect
            h.expect(rect.x >= 0 and rect.x+rect.width <= 800 and rect.width > 0).equals(true)
            if variant=="eidos" then ui:find({class="layouts"}):press("Enter") h.advance(300) end
        end
        h.expect(ui:diagnostics()).count(0)
    end)
end
test("Drift expands over its player and collapses after exit",function(h)
    local ui = h.mount({width=1280,props={variant="drift"}})
    h.advance(400)
    ui:find({class="capsule"}):hover()
    h.advance(400)
    h.expect(ui:find({class="detail"}).visible).equals(true)
    ui:leave()
    h.advance(400)
    h.expect(ui:find({class="capsule"}).rect.width).equals(201)
    h.expect(ui:diagnostics()).count(0)
end)

test("Rammi follows output mute changes at a constant volume", function(h)
    local ui = h.mount({width=1280, props={variant="rammi"}, services={
        ["mesh.audio"]={available=true, percent=51, muted=false},
    }})
    for _, muted in {false, true, false} do
        h.service("mesh.audio", {muted=muted})
        h.advance(300)
        h.expect(ui:find({class="output-glyph"}).attrs.name).equals(muted and "audio-volume-muted" or "audio-volume-medium")
        local button = ui:find({ref="outputMute"})
        h.expect(button.attrs.title).equals(muted and "Unmute" or "Mute")
        button:tap()
    end
    h.expect(ui:diagnostics()).count(0)
end)

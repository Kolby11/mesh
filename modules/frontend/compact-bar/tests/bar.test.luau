local test = require("mesh.test")
for _,variant in {"minimal","forest","lickintosh"} do
    test(variant .. " bar",function(h)
        local ui = h.mount({width=1440,props={variant=variant},services={
            ["mesh.recorder"]={available=true,recording=true,started_at=os.time()-61},
            ["mesh.audio"]={available=true,percent=43,muted=false},
            ["mesh.power"]={available=true,level=78,charging=false,time_remaining_minutes=140,energy_now_watt_hours=44,energy_full_watt_hours=56},
            ["mesh.power-profile"]={available=true,profile="balanced",profiles={"power-saver","balanced","performance"}},
            ["mesh.wm"]={available=true,active_workspace=3,workspaces={}},
            ["mesh.media"]={available=true,title="Wants For Everyone",artist="Slippers",player="Spotify",playback_state="playing"},
        }})
        h.advance(500)
        h.expect(ui:diagnostics()).count(0)
        if variant=="minimal" then
            h.expect(ui:text()).contains("1:")
        elseif variant=="forest" then
            ui:find({ref="power"}):tap()
            h.advance(300)
            h.expect(ui:popups()).count(1)
            ui:find({role="button",name="Performance"}):tap()
            h.expect(ui:calls("mesh.power-profile")[1].args).equals({profile="performance"})
        end
    end)
end
for _,variant in {"forest","lickintosh"} do
    test(variant .. " islands sit in the middle of the bar",function(h)
        local ui = h.mount({width=1440,props={variant=variant}})
        h.advance(500)
        local bar = ui:find({class="bar"}).rect
        for _,island in ui:all({class="island"}) do
            local above = island.rect.y - bar.y
            local below = bar.y + bar.height - island.rect.y - island.rect.height
            h.expect(above >= 1 and math.abs(above - below) <= 1).equals(true)
        end
        local clock = ui:find({ref="clock"}).rect
        h.expect(clock.y >= bar.y and clock.y + clock.height <= bar.y + bar.height).equals(true)
    end)
end
for _,variant in {"forest","lickintosh"} do
    test(variant .. " buttons are named for what they do, not for the figure they show",function(h)
        local ui = h.mount({width=1440,props={variant=variant},services={
            ["mesh.audio"]={available=true,percent=43,muted=false},
            ["mesh.power"]={available=true,level=78,charging=false,energy_full_watt_hours=56},
            ["mesh.notifications"]={available=true,notifications={{id=1,summary="Sent",body="",app_name="Transfer"}}},
        }})
        h.advance(500)
        h.expect(ui:find({ref="outputMute"}).name).equals("Mute, 43%")
        h.expect(ui:find({ref="power"}).name).equals("Power, 78%")
        h.expect(ui:find({role="button",name="Notifications, 1"})).exists()
    end)
end

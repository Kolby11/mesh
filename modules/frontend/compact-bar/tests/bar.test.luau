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
        local sound = variant == "forest" and "audio" or "outputMute"
        h.expect(ui:find({ref=sound}).name).equals(variant == "forest" and "Sound, 43%" or "Mute, 43%")
        h.expect(ui:find({ref="power"}).name).equals("Power, 78%")
        h.expect(ui:find({role="button",name="Notifications, 1"})).exists()
    end)
end

test("the forest title opens the player, and the search only when nothing plays",function(h)
    for title,surface in {["Song"]="@mesh/compact-controls",[""]="launcher"} do
        local ui = h.mount({width=1440,props={variant="forest"},services={["mesh.media"]={available=true,title=title,playback_state="paused"}}})
        h.advance(300)
        ui:find({class="title"}):click()
        h.expect(ui:surface_requests("toggle")[1].surface).equals(surface)
    end
end)

test("the forest volume opens the mixer under the status island",function(h)
    local ui = h.mount({width=1440,output={width=1440,height=900},props={variant="forest"},services={
        ["mesh.audio"]={available=true,percent=43,muted=false},
        ["mesh.audio-devices"]={available=true,sinks={{id=1,name="Speakers",default=true,volume=43,muted=false},{id=2,name="Headset",default=false,volume=80,muted=false}},sources={},streams={}},
    }})
    h.advance(500)
    ui:find({ref="audio"}):hover()
    ui:find({ref="audio"}):tap()
    h.advance(500)
    h.expect(ui:popups()).count(1)
    ui:find({role="radio",name="Use Headset"}):click()
    ui:find({role="button",name="Mute Speakers"}):click()
    ui:find({role="slider",name="Volume of Headset"}):press("ArrowUp")
    local calls = ui:calls("mesh.audio-devices")
    h.expect(calls[1].args.id).equals(2)
    h.expect(calls[2].method).equals("set_muted")
    h.expect(calls[3].args.percent).equals(85)
    h.expect(ui:diagnostics()).count(0)
end)

local function busy_services()
    local tray = {}
    for id = 1, 6 do
        tray[id] = { id = "tray-" .. id, application_id = "demo", title = "Tray " .. id, status = "Active",
            icon_name = "settings", category = "ApplicationStatus", attention_icon_name = "", overlay_icon_name = "",
            tooltip_title = "", tooltip_text = "", icon_theme_path = "", menu = "", item_is_menu = false }
    end
    return {
        ["mesh.audio"] = { available = true, percent = 100, muted = false },
        ["mesh.audio-devices"] = { available = true, sinks = { { id = 1, name = "Speakers", default = true, volume = 43, muted = false } }, sources = {}, streams = {} },
        ["mesh.power"] = { available = true, level = 100, charging = true },
        ["mesh.wm"] = { available = true, active_workspace = 3, workspaces = {} },
        ["mesh.tray"] = { available = true, items = tray },
        ["mesh.media"] = { available = true, title = "A title far longer than the bar has room for", artist = "Band", player = "p", playback_state = "playing" },
    }
end

for _, variant in { "forest", "lickintosh" } do
    for _, width in { 380, 600, 800, 1001, 1151, 1280, 1440 } do
        test(variant .. " keeps its controls apart and on a " .. width .. " px bar", function(h)
            local ui = h.mount({ width = width, output = { width = width, height = 800 }, props = { variant = variant },
                services = busy_services(), settings = { shell = { i18n = { locale = "de" } } } })
            h.advance(500)
            local buttons = {}
            for _, button in ui:all({ role = "button" }) do
                if button.visible and button.surface == nil then buttons[#buttons + 1] = button end
            end
            h.expect(#buttons).above(8)
            for index, button in buttons do
                local rect = button.rect
                h.expect(rect.x >= 0 and rect.x + rect.width <= width).equals(true)
                for other = index + 1, #buttons do
                    local next_rect = buttons[other].rect
                    local across = math.min(rect.x + rect.width, next_rect.x + next_rect.width) - math.max(rect.x, next_rect.x)
                    local down = math.min(rect.y + rect.height, next_rect.y + next_rect.height) - math.max(rect.y, next_rect.y)
                    h.expect(across <= 1 or down <= 1).equals(true)
                end
            end
            h.expect(ui:diagnostics()).count(0)
        end)
    end
end

test("the forest mixer is no wider than a 380 px bar", function(h)
    local ui = h.mount({ width = 380, output = { width = 380, height = 800 }, props = { variant = "forest" }, services = busy_services() })
    h.advance(500)
    ui:find({ ref = "audio" }):hover()
    ui:find({ ref = "audio" }):tap()
    h.advance(500)
    h.expect(ui:popups()).count(1)
    h.expect(ui:find({ class = "panel" }).rect.width).below(381)
    local island = ui:find({ ref = "status" }).rect
    h.expect(island.x >= 0 and island.x + island.width <= 380).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

test("the forest power flyout gives each power profile label its full line height", function(h)
    local ui = h.mount({
        width = 1440,
        output = { width = 1440, height = 900 },
        props = { variant = "forest" },
        theme = "@mesh/forest-night",
        settings = { shell = { fonts = { base_size = 16, ui_family = "JetBrainsMono Nerd Font" } } },
        services = {
            ["mesh.power"] = { available = true, level = 0, charging = false },
            ["mesh.power-profile"] = { available = true, profile = "balanced", profiles = { "power-saver", "balanced", "performance" } },
        },
    })
    h.advance(500)
    ui:find({ ref = "power" }):tap()
    h.advance(300)
    h.expect(ui:popups()).count(1)
    for _, name in { "Saver", "Balanced", "Performance" } do
        local button = ui:find({ role = "button", name = name }).rect
        local label = ui:find({ tag = "text", text = name }).rect
        h.expect(label.height).above(18)
        h.expect(label.y >= button.y and label.y + label.height <= button.y + button.height).equals(true)
        h.expect(label.x >= button.x and label.x + label.width <= button.x + button.width).equals(true)
    end
    h.expect(ui:diagnostics()).count(0)
end)

local test = require("mesh.test")
for _,variant in {"minimal","forest","lickintosh"} do
    test(variant .. " dashboard",function(h)
        local ui = h.mount({width=1280,output={width=1280,height=850},props={variant=variant},services={
            ["mesh.wallpapers"]={available=true,wallpapers={
                {name="A",path="/a.jpg",thumbnail=""}, {name="B",path="/b.jpg",thumbnail=""},
                {name="C",path="/c.jpg",thumbnail=""}, {name="D",path="/d.jpg",thumbnail=""},
            }},
            ["mesh.audio"]={available=true,percent=43,muted=false},
            ["mesh.brightness"]={available=true,level=68},
            ["mesh.network"]={available=true,wifi_enabled=true,ssid="Home"},
            ["mesh.bluetooth"]={available=true,powered=true},
            ["mesh.media"]={available=true,title="Wants For Everyone",artist="Slippers",player="Spotify",playback_state="playing"},
            ["mesh.idle"]={available=true,inhibited=false},
            ["mesh.system"]={available=true,cpu=21,memory_used=8000000000,memory_total=16000000000,gpu=35},
            ["mesh.notifications"]={available=true,notifications={{id=1,summary="Sent",body="1 file to iPhone",app_name="Transfer"}}},
        }})
        h.advance(500)
        h.expect(ui:diagnostics()).count(0)
        h.expect(ui:all({role="slider"})).count(variant == "forest" and 3 or 2)
        if variant == "minimal" then
            ui:tap(590,330)
            h.expect(ui:calls("mesh.audio")).count(1)
            h.expect(ui:calls("mesh.audio")[1].args.percent).above(60)
            ui:tap(590,460)
            h.expect(ui:calls("mesh.audio")[2].args.percent).below(30)
            local volume = ui:find({role="slider",name="Volume"})
            volume:focus()
            h.advance(100)
            h.expect(ui:all({class="lv-focused"})).count(1)
            ui:wheel(590,390,1)
            h.expect(ui:calls("mesh.audio")[3].args.percent).equals(ui:calls("mesh.audio")[2].args.percent + 5)
            ui:wheel(690,390,-1)
            h.expect(ui:calls("mesh.brightness")).count(1)
            ui:press("ArrowUp")
            h.expect(ui:calls("mesh.audio")[4].args.percent).above(ui:calls("mesh.audio")[3].args.percent)
            ui:press("Tab")
            h.advance(60)
            h.expect(ui:find({role="slider",name="Brightness"}).focused).equals(true)
            ui:press("ArrowDown")
            h.expect(ui:calls("mesh.brightness")).count(2)
            h.expect(ui:find({ref="wallpapers"}).attrs.title).equals("Wallpapers")
            ui:find({role="button",name="Wi-Fi"}):tap()
            h.expect(ui:calls("mesh.network")[1].args).equals({enabled=false})
            ui:find({role="button",name="Dismiss"}):tap()
            h.expect(ui:calls("mesh.notifications")[1].method).equals("dismiss")
            ui:find({ref="wallpapers"}):tap()
            h.advance(300)
            h.expect(ui:find({class="mn-film"}).visible).equals(true)
            h.expect(ui:find({ref="photo2"}).focused).equals(true)
            ui:press("ArrowRight")
            h.advance(100)
            h.expect(ui:find({ref="photo3"}).focused).equals(true)
            ui:press("ArrowRight")
            h.advance(100)
            h.expect(ui:find({ref="photo3"}).name).equals("C")
            ui:press("ArrowLeft")
            h.advance(100)
            h.expect(ui:find({ref="photo2"}).focused).equals(true)
        elseif variant == "lickintosh" then
            ui:find({role="button",name="Bluetooth"}):tap()
            h.expect(ui:calls("mesh.bluetooth")[1].args).equals({enabled=false})
        else
            ui:find({role="button",name="Play or pause"}):tap()
            h.expect(ui:calls("mesh.media")[1].method).equals("play_pause")
            ui:find({ref="power"}):tap()
            h.advance(300)
            h.expect(ui:popups()).count(1)
        end
        h.expect(ui:diagnostics()).count(0)
    end)
end

local DEVICES = "mesh.audio-devices"

for _, variant in { "minimal", "forest", "lickintosh" } do
    test(variant .. " dashboard reaches each playing application's volume and mute", function(h)
        local ui = h.mount({ width = 1280, output = { width = 1280, height = 850 }, props = { variant = variant }, services = {
            ["mesh.audio"] = { available = true, percent = 43, muted = false },
            [DEVICES] = {
                available = true,
                sinks = { { id = 40, name = "Speakers", default = true, volume = 43, muted = false } },
                sources = {},
                streams = {
                    { id = 70, name = "Firefox", default = false, volume = 30, muted = false },
                    { id = 71, name = "Spotify", default = false, volume = 80, muted = true },
                },
            },
        } })
        h.advance(500)
        h.expect(ui:query({ role = "slider", name = "Volume of Firefox" })).missing()
        ui:find({ role = "button", name = "Per-application volume" }):click()
        h.expect(tonumber(ui:find({ role = "slider", name = "Volume of Firefox" }).value)).equals(30)
        ui:find({ role = "slider", name = "Volume of Firefox" }):press("ArrowUp")
        ui:find({ role = "button", name = "Unmute Spotify" }):click()
        local calls = ui:calls(DEVICES)
        h.expect(calls).count(2)
        h.expect(calls[1].method).equals("set_volume")
        h.expect(calls[1].args.id).equals(70)
        h.expect(calls[1].args.percent).equals(35)
        h.expect(calls[1].status).equals("completed")
        h.expect(calls[2].method).equals("set_muted")
        h.expect(calls[2].args.id).equals(71)
        h.expect(calls[2].args.muted).equals(false)
        h.expect(ui:diagnostics()).count(0)
    end)
end

local function mixer_open(h, variant, height)
    local streams = {}
    for index = 1, 12 do
        streams[index] = { id = index, name = "Player " .. index, default = false, volume = 50, muted = false }
    end
    local ui = h.mount({ width = 1280, output = { width = 1280, height = height }, props = { variant = variant }, services = {
        ["mesh.audio"] = { available = true, percent = 43, muted = false },
        ["mesh.wallpapers"] = { available = true, wallpapers = { { name = "A", path = "/a.jpg", thumbnail = "" } } },
        [DEVICES] = { available = true, sinks = {}, sources = {}, streams = streams },
    } })
    h.advance(500)
    ui:find({ role = "button", name = "Per-application volume" }):click()
    h.advance(300)
    return ui
end

test("the lickintosh mixer leaves the drawer's height alone and gives the tiles back", function(h)
    local ui = mixer_open(h, "lickintosh", 850)
    local drawer = ui:find({ class = "drawer-clip" }).rect
    local last = ui:find({ class = "li-edit" }).rect
    h.expect(last.y + last.height <= drawer.y + drawer.height).truthy()
    h.expect(ui:query({ role = "slider", name = "Brightness" })).missing()
    ui:find({ role = "button", name = "Per-application volume" }):click()
    h.advance(100)
    h.expect(ui:find({ role = "slider", name = "Brightness" })).exists()
    h.expect(ui:query({ role = "slider", name = "Volume of Player 1" })).missing()
end)

test("the minimal deck opens one drawer at a time and stays on a short output", function(h)
    local ui = mixer_open(h, "minimal", 768)
    local deck = ui:find({ class = "mn-deck" }).rect
    h.expect(deck.y).above(0)
    h.expect(deck.y + deck.height).below(768)
    ui:find({ ref = "wallpapers" }):tap()
    h.advance(300)
    h.expect(ui:query({ class = "mn-mixer" })).missing()
    h.expect(ui:find({ class = "mn-film" })).exists()
    ui:find({ role = "button", name = "Per-application volume" }):click()
    h.advance(100)
    h.expect(ui:query({ class = "mn-film" })).missing()
end)

test("the forest panel grown from the bar reaches players, night light and the other panels", function(h)
    local ui = h.mount({ width = 1280, output = { width = 1280, height = 850 }, props = { variant = "forest", over_bar = true }, services = {
        ["mesh.media"] = { available = true, title = "Song", player = "a", players = { "a", "b" }, playback_state = "paused" },
        ["mesh.display"] = { available = true, night_light = false, night_light_kelvin = 4000 },
    } })
    h.advance(300)
    ui:find({ role = "button", name = "Next player" }):click()
    h.expect(ui:calls("mesh.media")[1].args.player).equals("b")
    ui:find({ role = "button", name = "Night light" }):click()
    h.expect(ui:calls("mesh.display")[1].args).equals({ enabled = true, kelvin = 4000 })
    ui:find({ role = "button", name = "Screen recorder" }):click()
    h.expect(ui:surface_requests("show")[1].surface).equals("recorder")
    h.expect(ui:diagnostics()).count(0)
end)

test("the minimal deck tells a missing notification service from an empty inbox", function(h)
    local ui = h.mount({ width = 1280, output = { width = 1280, height = 850 }, props = { variant = "minimal" } })
    h.advance(600)
    h.expect(ui:find({ class = "mn-empty" }).text).equals("Notifications unavailable")
    h.expect(ui:find({ role = "button", name = "Do not disturb" }).disabled).truthy()
    h.expect(ui:find({ class = "mn-headline" }).text).equals("Notifications")
    h.service("mesh.notifications", { notifications = {} })
    h.advance(100)
    h.expect(ui:find({ class = "mn-empty" }).text).equals("No notifications")
    h.expect(ui:find({ class = "mn-headline" }).text).equals("Notifications 0")
end)

test("the lickintosh sliders dim without their services", function(h)
    local ui = h.mount({ width = 1280, output = { width = 1280, height = 850 }, props = { variant = "lickintosh" } })
    h.advance(600)
    local volume = ui:find({ role = "slider", name = "Volume" })
    h.expect(volume.disabled).truthy()
    h.service("mesh.audio", { percent = 40, muted = false })
    h.advance(100)
    local live = ui:find({ role = "slider", name = "Volume" })
    h.expect(live.disabled).falsy()
    h.expect(volume.opacity).below(live.opacity)
end)

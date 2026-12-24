local test = require("mesh.test")

local function services()
    return {
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.media"] = {
            title = "Blue Monday", artist = "New Order", player = "mpv",
            playback_state = "paused", position = 60, length = 240,
        },
        ["mesh.notifications"] = { notifications = {
            { id = 7, app_name = "Mail", summary = "Lunch at noon", body = "Bring the drawings" },
            { id = 8, app_name = "", summary = "Backup finished", body = "" },
        } },
    }
end

local function mount(h, options)
    options = options or {}
    options.services = options.services or services()
    local ui = h.mount(options)
    h.advance(600)
    return ui
end

local function slovak()
    return { settings = { shell = { i18n = { locale = "sk" } } } }
end

local function label(ui, class)
    return ui:find({ class = class }).attrs["aria-label"]
end

test("the shop clock tells the time and the date", function(h)
    local ui = mount(h)
    local now = h.now()
    h.expect(label(ui, "clock-tool")).contains(os.date("%M", now)).contains(os.date("%Y", now))
    h.expect(ui:text()).contains(string.upper(os.date("%a %d %b", now)))
    local before = label(ui, "clock-tool")
    h.advance(61000)
    h.expect(label(ui, "clock-tool")).differs(before)
    h.expect(ui:diagnostics()).count(0)
end)

test("the shipping tag names the network", function(h)
    local ui = mount(h)
    h.expect(label(ui, "tag-tool")).equals("Attic, signal 55%")
    h.expect(ui:text()).contains("WI-FI").contains("Attic")
    h.expect(ui:all({ class = "tag-bar-on", hidden = true })).count(3)
    h.service("mesh.network", { kind = "ethernet", interface_name = "eth0" })
    h.expect(label(ui, "tag-tool")).equals("WIRED")
    h.expect(ui:text()).contains("WIRED").contains("eth0")
    h.expect(ui:all({ class = "tag-bar-on", hidden = true })).count(4)
    h.service("mesh.network", { kind = "none", connectivity = "none" })
    h.expect(label(ui, "tag-tool")).equals("OFFLINE")
    h.expect(ui:text()).contains("OFFLINE").contains("unplugged")
    h.expect(ui:all({ class = "tag-bar-on", hidden = true })).count(0)
    h.expect(ui:all({ class = "tag-card-off" })).count(1)
    h.service("mesh.network", { available = false })
    h.expect(ui:text()).contains("OFFLINE")
    h.expect(ui:diagnostics()).count(0)
end)

test("the work radio shows the track and drives the player", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("Blue Monday").contains("New Order")
    ui:find({ role = "button", name = "Play" }):click()
    ui:find({ role = "button", name = "Next track" }):click()
    ui:find({ role = "button", name = "Previous track" }):click()
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("play_pause")
    h.expect(calls[2].method).equals("next")
    h.expect(calls[3].method).equals("previous")
    h.service("mesh.media", { playback_state = "playing", artist = "" })
    h.expect(ui:text()).contains("mpv").lacks("New Order")
    h.expect(ui:find({ role = "button", name = "Pause" }).pressed).truthy()
end)

test("the work radio plays static without a track", function(h)
    local ui = mount(h)
    h.service("mesh.media", { title = "", artist = "", playback_state = "stopped", length = 0 })
    h.expect(ui:text()).contains("~ static ~").contains("no station tuned").lacks("Blue Monday")
    h.expect(ui:find({ role = "button", name = "Play" }).disabled).truthy()
    h.expect(ui:find({ role = "button", name = "Next track" }).disabled).truthy()
    h.expect(ui:find({ role = "button", name = "Previous track" }).disabled).truthy()
    h.service("mesh.media", { available = false })
    h.expect(ui:text()).contains("~ static ~")
    h.expect(ui:diagnostics()).count(0)
end)

test("the spirit level reads the volume and its screws and vial change it", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("VOLUME 40%")
    h.expect(label(ui, "level-vial")).equals("Volume 40%, click the vial to mute")
    ui:find({ role = "button", name = "Volume up" }):click()
    ui:find({ role = "button", name = "Volume down" }):click()
    ui:find({ class = "level-vial" }):click()
    local calls = ui:calls("mesh.audio")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("volume_up")
    h.expect(calls[2].method).equals("volume_down")
    h.expect(calls[3].method).equals("toggle_mute")
    h.service("mesh.audio", { muted = true })
    h.expect(ui:text()).contains("VOLUME · MUTED")
    h.expect(label(ui, "level-vial")).equals("Muted, click the vial to unmute")
    h.expect(ui:find({ class = "level-vial" }).pressed).truthy()
end)

test("scrolling over the spirit level raises and lowers the volume", function(h)
    local ui = mount(h)
    ui:find({ class = "level-vial" }):wheel(1)
    ui:find({ class = "level-vial" }):wheel(-1)
    local calls = ui:calls("mesh.audio")
    h.expect(calls).count(2)
    h.expect(calls[1].method).equals("volume_up")
    h.expect(calls[2].method).equals("volume_down")
end)

test("the spirit level is inert without audio", function(h)
    local ui = mount(h)
    h.service("mesh.audio", { available = false })
    h.expect(ui:text()).contains("VOLUME · NO AUDIO")
    h.expect(label(ui, "level-vial")).equals("Audio unavailable")
    h.expect(ui:find({ class = "level-vial" }).disabled).truthy()
    h.expect(ui:find({ role = "button", name = "Volume up" }).disabled).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("the tape measure reads the battery", function(h)
    local ui = mount(h)
    h.expect(label(ui, "tape-tool")).equals("BATTERY 64%")
    h.expect(ui:find({ class = "tape-case-value" }).text).equals("64")
    h.expect(ui:all({ class = "tape-lock-on" })).count(0)
    h.service("mesh.power", { charging = true, level = 70 })
    h.expect(label(ui, "tape-tool")).equals("CHARGING 70%")
    h.expect(ui:text()).contains("CHARGING 70%")
    h.expect(ui:all({ class = "tape-lock-on" })).count(1)
    h.service("mesh.power", { charging = false, level = 0, energy_full_watt_hours = 0 })
    h.expect(label(ui, "tape-tool")).equals("ON MAINS POWER")
    h.expect(ui:find({ class = "tape-case-value" }).text).equals("AC")
    h.expect(ui:all({ class = "tape-lock-on" })).count(0)
end)

test("the clipboard lists notifications and ticks them off", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("Lunch at noon").contains("Mail — Bring the drawings").contains("Backup finished")
        .contains("System")
    h.expect(ui:query({ class = "clip-empty" })).missing()
    ui:find({ role = "button", name = "Mark Lunch at noon done" }):click()
    ui:find({ role = "button", name = "CLEAR" }):click()
    ui:find({ role = "button", name = "mute alerts" }):click()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("dismiss")
    h.expect(calls[1].args.id).equals(7)
    h.expect(calls[2].method).equals("clear")
    h.expect(calls[3].method).equals("set_dnd")
    h.expect(calls[3].args.enabled).equals(true)
    h.service("mesh.notifications", { dnd = true })
    h.expect(ui:find({ role = "button", name = "alerts muted" }).pressed).truthy()
end)

test("the clipboard keeps the five newest and counts the rest", function(h)
    local ui = mount(h)
    local list = {}
    for index = 1, 7 do
        list[index] = { id = index, app_name = "Mail", summary = "Letter" .. index, body = "" }
    end
    h.service("mesh.notifications", { notifications = list })
    h.expect(ui:all({ class = "clip-line" })).count(5)
    h.expect(ui:text()).contains("Letter1").contains("Letter5").lacks("Letter6").contains("+ 2 more")
end)

test("a notification without a summary is listed by its application", function(h)
    local ui = mount(h)
    h.service("mesh.notifications", { notifications = { { id = 3, app_name = "Chat", summary = "", body = "" } } })
    h.expect(ui:find({ class = "clip-summary" }).text).equals("Chat")
    h.expect(ui:find({ class = "clip-check" }).attrs["aria-label"]).equals("Mark Chat done")
end)

test("an empty clipboard says so and hides its footer", function(h)
    local ui = mount(h)
    h.service("mesh.notifications", { notifications = {} })
    h.expect(ui:text()).contains("Nothing on the list. Go build something.")
    h.expect(ui:query({ role = "button", name = "CLEAR" })).missing()
    h.service("mesh.notifications", { available = false })
    h.expect(ui:text()).contains("Nothing on the list. Go build something.")
    h.expect(ui:find({ class = "clip-quiet" }).disabled).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("the pegboard reads in Slovak", function(h)
    local ui = mount(h, slovak())
    h.expect(label(ui, "tag-tool")).equals("Attic, signál 55 %")
    h.expect(label(ui, "level-vial")).equals("Hlasitosť 40 %, kliknutím na libelu stlmíte")
    h.expect(label(ui, "tape-tool")).equals("BATÉRIA 64 %")
    h.expect(ui:text()).contains("HLASITOSŤ 40 %").contains("Treba urobiť").contains("RÁDIO").contains("Systém")
        .contains("VYMAZAŤ")
    h.expect(ui:find({ role = "button", name = "Ďalšia skladba" })).exists()
    h.expect(ui:find({ role = "button", name = "Označiť Lunch at noon ako hotové" })).exists()
    h.expect(ui:find({ role = "button", name = "stlmiť upozornenia" })).exists()
    h.expect(ui:diagnostics()).count(0)
end)

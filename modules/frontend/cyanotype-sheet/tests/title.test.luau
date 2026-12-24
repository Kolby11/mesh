local test = require("mesh.test")

local function services()
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 0 } },
        },
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.system"] = { cpu = 25 },
        ["mesh.media"] = {
            title = "Blue Monday", artist = "New Order", player = "mpv",
            playback_state = "paused", position = 60, length = 240,
        },
        ["mesh.notifications"] = { notifications = {
            { id = 7, app_name = "Mail", summary = "Lunch at noon", body = "Bring the drawings" },
            { id = 8, app_name = "Chat", summary = "", body = "" },
        } },
    }
end

local function mount(h, part, options)
    options = options or {}
    options.services = options.services or services()
    options.props = { part = part }
    local ui = h.mount(options)
    h.advance(600)
    return ui
end

local function slovak()
    return { settings = { shell = { i18n = { locale = "sk" } } } }
end

local function label(ui, query)
    return ui:find(query).attrs["aria-label"]
end

local function meter_labels(ui)
    local list = {}
    for _, node in ui:all({ class = "ct-dim" }) do
        list[#list + 1] = node.attrs["aria-label"]
    end
    return list
end

local function captions(ui)
    local list = {}
    for _, node in ui:all({ class = "ct-dim-caption" }) do
        list[#list + 1] = node.text
    end
    return list
end

test("the drawing sheet and its reserves mount cleanly", function(h)
    local ui = mount(h, "sheet")
    h.expect(ui:all({ class = "cs-title", hidden = true })).count(2)
    h.expect(ui:text()).count(0)
    h.expect(ui:diagnostics()).count(0)
    ui = mount(h, "sheet", slovak())
    h.expect(ui:diagnostics()).count(0)
end)

test("the reserve parts are empty", function(h)
    local ui = mount(h, "reserve-top")
    h.expect(ui:text()).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("the title block's sheet numbers follow the window manager and focus on click", function(h)
    local ui = mount(h, "title")
    local sheets = ui:all({ class = "tb-sheet" })
    h.expect(sheets).count(5)
    h.expect(sheets[1].attrs["aria-label"]).equals("Sheet 1")
    h.expect(sheets[1].text).equals("01")
    h.expect(sheets[2].pressed).truthy()
    h.expect(ui:text()).contains("OF 05")
    h.service("mesh.wm", { active_workspace = 1 })
    sheets = ui:all({ class = "tb-sheet" })
    h.expect(sheets[1].pressed).truthy()
    h.expect(sheets[2].pressed).falsy()
    sheets[4]:click()
    local calls = ui:calls("mesh.wm")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("focus_workspace")
    h.expect(calls[1].args.id).equals(4)
    h.expect(ui:diagnostics()).count(0)
end)

test("the title block shows the time and the date", function(h)
    local ui = mount(h, "title")
    local now = h.now()
    local before = ui:find({ class = "tb-time" }).text
    h.expect(before).contains(os.date("%M", now))
    h.expect(ui:text()).contains(os.date("%d.%m.%Y", now))
    h.advance(61000)
    h.expect(ui:find({ class = "tb-time" }).text).differs(before)
end)

test("the NET and PWR cells report the link and the battery and open Settings", function(h)
    local ui = mount(h, "title")
    h.expect(label(ui, { class = "tb-net" })).equals("NET ATTIC · 55%. Open Settings")
    h.expect(label(ui, { class = "tb-pwr" })).equals("PWR 64%. Open Settings")
    h.service("mesh.network", { kind = "ethernet" })
    h.service("mesh.power", { charging = true, level = 70 })
    h.expect(label(ui, { class = "tb-net" })).equals("NET WIRED. Open Settings")
    h.expect(label(ui, { class = "tb-pwr" })).equals("PWR 70% · CHG. Open Settings")
    h.service("mesh.network", { kind = "none", connectivity = "none" })
    h.service("mesh.power", { charging = false, level = 0, energy_full_watt_hours = 0 })
    h.expect(label(ui, { class = "tb-net" })).equals("NET NO LINK. Open Settings")
    h.expect(label(ui, { class = "tb-pwr" })).equals("PWR MAINS. Open Settings")
    ui:find({ class = "tb-net" }):click()
    ui:find({ class = "tb-pwr" }):click()
    ui:find({ role = "button", name = "Settings" }):click()
    local shown = ui:surface_requests("show")
    h.expect(shown).count(3)
    h.expect(shown[1].surface).equals("@mesh/settings")
    h.expect(ui:diagnostics()).count(0)
end)

test("a low battery is flagged in the title block and on its meter", function(h)
    local ui = mount(h, "title")
    h.expect(ui:all({ class = "tb-alert" })).count(0)
    h.expect(ui:all({ class = "ct-dim-alert" })).count(0)
    h.service("mesh.power", { level = 9 })
    h.expect(ui:all({ class = "tb-alert" })).count(1)
    h.expect(ui:all({ class = "ct-dim-alert" })).count(1)
    h.service("mesh.power", { charging = true })
    h.expect(ui:all({ class = "tb-alert" })).count(0)
end)

test("the dimension meters read the volume, the battery and the processor", function(h)
    local ui = mount(h, "title")
    h.expect(captions(ui)).equals({ "40 %", "64 %", "25 %" })
    h.expect(meter_labels(ui)).equals({
        "Volume 40%. Click to mute, scroll to adjust", "Battery 64%", "Processor load 25%",
    })
    h.service("mesh.audio", { muted = true })
    h.service("mesh.power", { charging = true, level = 70 })
    h.service("mesh.system", { cpu = 95 })
    h.expect(captions(ui)).equals({ "MUTED", "70 %", "95 %" })
    h.expect(meter_labels(ui)).equals({ "Muted. Click to unmute", "Charging, 70%", "Processor load 95%" })
    h.expect(ui:all({ class = "ct-dim-alert" })).count(2)
end)

test("the dimension meters say what they cannot read", function(h)
    local ui = mount(h, "title")
    h.service("mesh.audio", { available = false })
    h.service("mesh.power", { level = 0, energy_full_watt_hours = 0 })
    h.service("mesh.system", { available = false })
    h.expect(captions(ui)).equals({ "—", "MAINS", "—" })
    local labels = meter_labels(ui)
    h.expect(labels[1]).equals("Volume: no audio service")
    h.expect(labels[2]).equals("No battery: running on mains power")
    h.expect(labels[3]).equals("Processor load: no system service")
    h.expect(ui:diagnostics()).count(0)
end)

test("the volume meter mutes on click and follows the wheel", function(h)
    local ui = mount(h, "title")
    ui:find({ ref = "volumeButton" }):click()
    ui:find({ ref = "volumeButton" }):wheel(1)
    ui:find({ ref = "volumeButton" }):wheel(-1)
    local calls = ui:calls("mesh.audio")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("toggle_mute")
    h.expect(calls[2].method).equals("volume_up")
    h.expect(calls[3].method).equals("volume_down")
end)

test("note 1 names the track and drives the player", function(h)
    local ui = mount(h, "title")
    h.expect(ui:text()).contains("NOW PLAYING: BLUE MONDAY — NEW ORDER").contains("1:00 / 4:00")
    ui:find({ role = "button", name = "PLAY" }):click()
    ui:find({ role = "button", name = "Next track" }):click()
    ui:find({ role = "button", name = "Previous track" }):click()
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("play_pause")
    h.expect(calls[2].method).equals("next")
    h.expect(calls[3].method).equals("previous")
    h.service("mesh.media", { playback_state = "playing", artist = "" })
    h.expect(ui:text()).contains("NOW PLAYING: BLUE MONDAY").lacks("NEW ORDER")
    h.expect(ui:find({ role = "button", name = "HOLD" }).pressed).truthy()
end)

test("note 1's elapsed time runs while the track plays", function(h)
    local ui = mount(h, "title")
    h.service("mesh.media", { playback_state = "playing", updated_at = h.now() })
    h.advance(5000)
    h.expect(ui:find({ class = "ct-progress-text" }).text).contains("/ 4:00").lacks("1:00 /")
end)

test("note 1 rests without a track", function(h)
    local ui = mount(h, "title")
    h.service("mesh.media", { title = "", artist = "", playback_state = "stopped", length = 0 })
    h.expect(ui:text()).contains("NO PLAYBACK IN PROGRESS").lacks("BLUE MONDAY").lacks("/ 4:00")
    h.expect(ui:find({ role = "button", name = "PLAY" }).disabled).truthy()
    h.expect(ui:find({ role = "button", name = "Next track" }).disabled).truthy()
    h.expect(ui:query({ class = "ct-progress" })).missing()
    h.service("mesh.media", { available = false })
    h.expect(ui:text()).contains("NO PLAYBACK IN PROGRESS")
    h.expect(ui:diagnostics()).count(0)
end)

test("note 2 counts the notifications and opens the revision table", function(h)
    local ui = mount(h, "title")
    h.expect(label(ui, { ref = "cyRevisions" })).equals("REVISIONS: 2 OPEN — LATEST: LUNCH AT NOON")
    h.expect(ui:find({ class = "ct-cloud" }).text).equals("2")
    h.expect(ui:query({ class = "ct-rev-row" })).missing()
    ui:find({ ref = "cyRevisions" }):tap()
    h.expect(ui:all({ class = "ct-rev-row" })).count(2)
    h.expect(ui:text()).contains("REVISION TABLE").contains("LUNCH AT NOON").contains("Bring the drawings")
        .contains("MAIL").contains("CHAT")
    local letters = ui:all({ class = "ct-rev-letter" })
    h.expect(letters[1].text).equals("B")
    h.expect(letters[2].text).equals("A")
    ui:all({ role = "button", name = "Dismiss this revision" })[1]:click()
    ui:find({ role = "button", name = "CLEAR ALL" }):click()
    ui:find({ role = "button", name = "HOLD ISSUE" }):click()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("dismiss")
    h.expect(calls[1].args.id).equals(7)
    h.expect(calls[2].method).equals("clear")
    h.expect(calls[3].method).equals("set_dnd")
    h.expect(calls[3].args.enabled).equals(true)
    h.service("mesh.notifications", { dnd = true })
    h.expect(ui:find({ role = "button", name = "ON HOLD" }).pressed).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("an empty revision table says so and has nothing to clear", function(h)
    local ui = mount(h, "title")
    h.service("mesh.notifications", { notifications = {} })
    h.expect(label(ui, { ref = "cyRevisions" })).equals("REVISIONS: NONE OUTSTANDING")
    h.expect(ui:query({ class = "ct-cloud" })).missing()
    ui:find({ ref = "cyRevisions" }):tap()
    h.expect(ui:text()).contains("NO REVISIONS RECORDED.")
    h.expect(ui:find({ role = "button", name = "CLEAR ALL" }).disabled).truthy()
end)

test("the title block reads in Slovak", function(h)
    local ui = mount(h, "title", slovak())
    h.expect(ui:all({ class = "tb-sheet" })[1].attrs["aria-label"]).equals("List 1")
    h.expect(ui:text()).contains("PRÁVE HRÁ: BLUE MONDAY — NEW ORDER").contains("VŠEOBECNÉ POZNÁMKY").contains("Z 05")
    h.expect(label(ui, { ref = "cyRevisions" })).equals("ZMENY: 2 OTVORENÉ — POSLEDNÁ: LUNCH AT NOON")
    h.expect(meter_labels(ui)).equals({
        "Hlasitosť 40 %. Kliknutím stlmíte, posúvaním upravíte", "Batéria 64 %", "Zaťaženie procesora 25 %",
    })
    h.expect(label(ui, { class = "tb-net" })).equals("SIEŤ ATTIC · 55\u{A0}%. Otvoriť Nastavenia")
    h.expect(label(ui, { class = "tb-pwr" })).equals("NAP. 64\u{A0}%. Otvoriť Nastavenia")
    h.expect(ui:find({ role = "button", name = "HRAŤ" })).exists()
    ui:find({ ref = "cyRevisions" }):tap()
    h.expect(ui:text()).contains("TABUĽKA ZMIEN")
    h.expect(ui:find({ role = "button", name = "POZDRŽAŤ" })).exists()
    h.expect(ui:diagnostics()).count(0)
end)

test("a playing track repaints once a second", function(h)
    local ui = mount(h, "title")
    h.service("mesh.media", { playback_state = "playing", length = 100, updated_at = h.now() })
    h.advance(1000)
    local m = ui:measure("one second of playback", function() h.advance(1000) end)
    h.expect(m.frames.max).below(4)
end)

local test = require("mesh.test")

local function playing(h)
    return { available = true, playback_state = "playing", player = "firefox.instance_1_87", title = "Song",
        artist = "Artist", length = 300, position = 1, updated_at = math.floor(h.now()) }
end

local function mount(h, services)
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 }, services = services })
    h.advance(600)
    return ui
end

local function open_tab(h, ui, name)
    ui:find({ name = "Show all panels" }):click()
    h.advance(500)
    ui:find({ class = "st-tab", name = name }):click()
    h.advance(900)
end

test("the covered status face does not animate under an open panel", function(h)
    local ui = mount(h, { ["mesh.media"] = playing(h) })
    h.expect(ui:all({ class = "st-eq-on", hidden = true })).count(3)
    open_tab(h, ui, "Shortcuts")
    h.expect(ui:all({ class = "st-eq-on", hidden = true })).count(0)
    ui:find({ name = "Close the panel" }):click()
    h.advance(900)
    h.expect(ui:all({ class = "st-eq-on", hidden = true })).count(3)
end)

test("compositor glass is requested once per wanted value", function(h)
    local ui = mount(h, { ["mesh.wm"] = { available = true, active_workspace = 1, workspaces = {} } })
    local function requests()
        local count = 0
        for _, call in ui:calls("mesh.wm") do
            if call.method == "set_glass_enabled" then count += 1 end
        end
        return count
    end
    h.expect(requests()).equals(1)
    for id = 2, 5 do
        h.service("mesh.wm", { active_workspace = id })
        h.advance(100)
    end
    -- The workspace activity covers the status face for a moment.
    h.advance(3000)
    open_tab(h, ui, "Workspaces")
    h.service("mesh.wm", { active_workspace = 3 })
    h.advance(300)
    h.expect(requests()).equals(1)
    -- A restarted provider has forgotten the request.
    h.service("mesh.wm", { available = false })
    h.advance(100)
    h.service("mesh.wm", { available = true })
    h.advance(100)
    h.expect(requests()).equals(2)
end)

test("a timer that ends under an open panel says so in its header", function(h)
    local ui = mount(h)
    open_tab(h, ui, "Clock")
    ui:find({ class = "ck-preset", name = "1 min" }):click()
    h.advance(100)
    ui:press("PageDown", { ctrl = true })
    h.advance(900)
    h.expect(ui:all({ class = "is-nav-notice" })).count(0)
    h.advance(60000)
    h.expect(ui:find({ class = "is-nav-notice-text" }).text).equals("Timer finished")
    h.advance(9000)
    h.expect(ui:all({ class = "is-nav-notice" })).count(0)
end)

test("the media panel names the player without its instance suffix", function(h)
    local ui = mount(h, { ["mesh.media"] = playing(h) })
    open_tab(h, ui, "Media")
    h.expect(ui:find({ class = "md-player" }).text).equals("firefox")
end)

test("the sound page mixes applications below the outputs", function(h)
    local ui = mount(h, { ["mesh.audio"] = { available = true, percent = 40 }, ["mesh.audio-devices"] = {
        available = true,
        sinks = { { id = 1, name = "Speakers", default = true, volume = 40, muted = false } }, sources = {},
        streams = { { id = 9, name = "Firefox", volume = 60, muted = false } },
    } })
    ui:find({ class = "st-glyph-button", name = "Volume 40%" }):click()
    h.advance(900)
    local outputs = ui:all({ role = "label", name = "Speakers" })
    h.expect(outputs).count(1)
    local level = ui:find({ role = "slider", name = "Volume of Firefox" })
    h.expect(level.rect.y).above(outputs[1].rect.y)
    ui:find({ name = "Mute Firefox" }):click()
    h.advance(50)
    local calls = ui:calls("mesh.audio-devices")
    h.expect(calls[#calls].method).equals("set_muted")
    h.expect(calls[#calls].args.id).equals(9)
    h.expect(calls[#calls].status).equals("completed")
    h.expect(ui:diagnostics()).count(0)
end)

test("a status button opens its own Controls page, which the user can leave", function(h)
    local ui = mount(h, { ["mesh.network"] = { available = true, wifi_enabled = true } })
    ui:find({ class = "st-glyph-button", name = "Offline" }):click()
    h.advance(900)
    h.expect(ui:query({ name = "Scan again" })).exists()
    local backs = ui:all({ role = "button", name = "Back" })
    backs[#backs]:click()
    h.advance(600)
    h.expect(ui:query({ name = "Scan again" })).missing()
    h.service("mesh.network", { wifi_enabled = false })
    h.advance(300)
    h.expect(ui:query({ name = "Scan again" })).missing()
end)

test("the Caffeine button tracks the active idle provider in both directions", function(h)
    local ui = mount(h, { ["mesh.idle"] = { available = true, inhibit_available = true, inhibited = false } })
    local function cup() return ui:find({ class = "st-awake", name = "Caffeine" }) end
    h.expect(cup().pressed).equals(false)
    cup():click()
    h.advance(200)
    h.expect(ui:calls("mesh.idle")[1].args.enabled).equals(true)
    h.expect(cup().pressed).equals(true)
    cup():click()
    h.advance(200)
    h.expect(ui:calls("mesh.idle")[2].args.enabled).equals(false)
    h.expect(cup().pressed).equals(false)
    h.service("mesh.idle", { inhibited = true })
    h.advance(100)
    h.expect(cup().pressed).equals(true)
end)

local test = require("mesh.test")

local GIB = 1073741824

local function app(id, name, state)
    local entry = { id = id, name = name, icon = "", pinned = false, running = false, focused = false, windows = 0 }
    for key, value in state or {} do
        entry[key] = value
    end
    return entry
end

local function mount(h, options)
    options = options or {}
    options.services = {
        ["mesh.system"] = {
            cpu = 25, cpu_history = { 0, 50, 100 }, temperature = 51.4,
            memory_used = 8 * GIB, memory_total = 16 * GIB, disk_used = 100 * GIB, disk_total = 400 * GIB,
        },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.media"] = {
            title = "Blue Monday", artist = "New Order", album = "Power", player = "mpv",
            playback_state = "paused", position = 60, length = 240,
        },
        ["mesh.apps"] = { apps = {
            app("files", "Files", { pinned = true }),
            app("terminal", "Terminal", { running = true, focused = true, windows = 1 }),
            app("editor", "Editor", { running = true, windows = 3 }),
        } },
        ["mesh.notifications"] = { notifications = {} },
    }
    return h.mount(options)
end

test("the system monitor follows the processor, memory and battery", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains(" 25%").contains("8.0G").contains("TMP 51°C").contains("▁▅█")
    h.expect(ui:text()).contains("BAT [")
    h.service("mesh.system", { cpu = 80, temperature = h.none })
    h.service("mesh.power", { level = 70, charging = true })
    h.expect(ui:text()).contains(" 80%").contains("TMP --").contains(" 70% +")
    h.service("mesh.system", { available = false })
    h.service("mesh.power", { charging = false, level = 0, energy_full_watt_hours = 0 })
    h.expect(ui:text()).contains("CPU NO DATA").contains("] AC").lacks("▁▅█")
    h.expect(ui:diagnostics()).count(0)
end)

test("the tape shows the track and drives the player", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("PAUSE ‖  BLUE MONDAY").contains("NEW ORDER / POWER").contains("01:00 [")
    ui:find({ role = "button", name = "[ PLAY  ]" }):click()
    ui:find({ role = "button", name = "[>>|]" }):click()
    ui:find({ role = "button", name = "[|<<]" }):click()
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("play_pause")
    h.expect(calls[2].method).equals("next")
    h.expect(calls[3].method).equals("previous")
    h.service("mesh.media", { title = "" })
    h.expect(ui:text()).contains("NO TAPE LOADED").lacks("BLUE MONDAY").lacks("01:00")
end)

test("the tape runs while the track plays and stops with it", function(h)
    local ui = mount(h)
    h.service("mesh.media", { playback_state = "playing", updated_at = h.now() })
    h.advance(5000)
    h.expect(ui:text()).contains("PLAY >  BLUE MONDAY").lacks("01:00 [")
    h.service("mesh.media", { playback_state = "paused", position = 65 })
    h.advance(3000)
    h.expect(ui:text()).contains("01:05 [")
end)

test("the job list shows running applications and switches to one", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("01 TERMINAL").contains("*RUN").contains("02 EDITOR").contains("x3").lacks("FILES")
    ui:all({ class = "crt-row" })[2]:click()
    h.expect(ui:calls("mesh.apps")[1].method).equals("activate")
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("editor")
    h.service("mesh.apps", { apps = {} })
    h.expect(ui:text()).contains("NO JOBS RUNNING")
end)

test("messages are listed, dismissed and cleared", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("NO NEW MESSAGES")
    h.service("mesh.notifications", { notifications = {
        { id = 7, app_name = "Mail", summary = "Lunch", body = "" },
        { id = 8, app_name = "Chat", summary = "Hello", body = "" },
    } })
    h.expect(ui:text()).contains("MAIL: Lunch").contains("CHAT: Hello").lacks("NO NEW MESSAGES")
    ui:all({ class = "crt-mini" })[1]:click()
    ui:find({ class = "crt-key-clear" }):click()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls[1].method).equals("dismiss")
    h.expect(calls[1].args.id).equals(7)
    h.expect(calls[2].method).equals("clear")
    h.service("mesh.notifications", { notifications = { { id = 8, app_name = "Chat", summary = "Hello", body = "" } } })
    h.expect(ui:query({ class = "crt-key-clear" })).missing()
end)

test("the tube reads in Slovak", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:text()).lacks("SYSTEM MONITOR").lacks("NO NEW MESSAGES").contains("BLUE MONDAY")
    h.expect(ui:diagnostics()).count(0)
end)

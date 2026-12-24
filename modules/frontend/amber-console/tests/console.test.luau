local test = require("mesh.test")

local function app(id, name, running)
    return { id = id, name = name, icon = "", pinned = false, running = running == true, focused = false, windows = 0 }
end

local function mount(h, options)
    options = options or {}
    options.services = {
        ["mesh.apps"] = { installed = { app("files", "Files", true), app("firefox", "Firefox"), app("terminal", "Terminal") } },
        ["mesh.wm"] = { active_workspace = 2, workspaces = { { id = 1, name = "", windows = 1 } } },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.media"] = { title = "Blue Monday", player = "mpv", playback_state = "paused" },
        ["mesh.session"] = {},
    }
    options.width = 1920
    local ui = h.mount(options)
    h.advance(200)
    return ui
end

-- A console the script opens is a popup, which takes a few frames to appear.
local function type_line(h, ui, text)
    ui:find({ ref = "amberCommand" }):type(text)
    h.advance(200)
end

local function enter(h, ui, text)
    type_line(h, ui, text)
    ui:find({ ref = "amberCommand" }):press("Enter")
    h.advance(200)
end

test("typing lists the matching applications and Enter starts the selected one", function(h)
    local ui = mount(h)
    type_line(h, ui, "fi")
    h.expect(ui:text()).contains("RUN WHAT?  2 MATCHES").contains("[RUN]")
    h.expect(ui:all({ class = "pr-out-app" })).count(2)
    ui:find({ ref = "amberCommand" }):press("ArrowDown")
    ui:find({ ref = "amberCommand" }):press("Enter")
    local calls = ui:calls("mesh.apps")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("activate")
    h.expect(calls[1].args.id).equals("firefox")
    h.expect(ui:diagnostics()).count(0)
end)

test("the Apps key lists every application and a click starts one", function(h)
    local ui = mount(h)
    h.service("mesh.apps", { installed = { app("gimp", "GIMP"), app("files", "Files") } })
    ui:all({ class = "pr-key" })[2]:click()
    h.advance(200)
    h.expect(ui:text()).contains("DIRECTORY OF APPS  ·  2 FILES")
    ui:all({ class = "pr-out-app" })[2]:click()
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("gimp")
end)

test("commands reach their services", function(h)
    local ui = mount(h)
    enter(h, ui, "ws 3")
    h.expect(ui:calls("mesh.wm")[1].method).equals("focus_workspace")
    h.expect(ui:calls("mesh.wm")[1].args.id).equals(3)
    enter(h, ui, "vol 30")
    h.expect(ui:calls("mesh.audio")[1].method).equals("set_volume")
    h.expect(ui:text()).contains("VOLUME SET TO 30%")
    enter(h, ui, "next")
    h.expect(ui:calls("mesh.media")[1].method).equals("next")
end)

test("a bad command and a missing service are reported", function(h)
    local ui = mount(h)
    enter(h, ui, "xyzzy")
    h.expect(ui:text()).contains("BAD COMMAND OR FILE NAME: XYZZY")
    ui:find({ ref = "amberCommand" }):press("Escape")
    h.service("mesh.audio", { available = false })
    enter(h, ui, "vol 30")
    h.expect(ui:text()).contains("AUDIO DEVICE NOT READY")
end)

test("the Power key opens the power menu", function(h)
    local ui = mount(h)
    ui:find({ ref = "amberPower" }):tap()
    h.expect(ui:text()).contains("POWER CONTROL").contains("SELECT AN OPERATION")
    h.service("mesh.session", { available = false })
    h.expect(ui:text()).contains("SESSION SERVICE OFFLINE")
    h.service("mesh.session", { available = true })
    ui:all({ class = "pr-out" })[2]:click()
    h.expect(ui:calls("mesh.session")).count(1)
    h.expect(ui:calls("mesh.session")[1].method).equals("reboot")
end)

test("the console reads in Slovak", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { locale = "sk" } } } })
    type_line(h, ui, "fi")
    h.expect(ui:text()).lacks("RUN WHAT?  2 MATCHES").lacks("HELP")
    ui:find({ ref = "amberPower" }):tap()
    h.expect(ui:text()).lacks("POWER CONTROL")
    h.expect(ui:diagnostics()).count(0)
end)

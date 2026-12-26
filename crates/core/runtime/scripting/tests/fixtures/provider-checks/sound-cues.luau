mesh.json.decode = function() return {} end
mesh.check_sound_file = function(path) return path == "/app/ping.oga" and path or nil end
task = { spawn = function(run) run() end }
local clock = 0
os = { clock = function() return clock end }

local FILES = {}
for _, cue in { "notification", "notification-low", "notification-critical", "message-new-email", "message-new-instant",
    "audio-volume-change", "battery-low", "battery-caution", "power-plug", "power-unplug", "device-added", "device-removed",
    "screen-recording-start", "screen-recording-stop", "desktop-login", "desktop-screen-lock", "desktop-screen-unlock",
    "authentication-error", "window-new", "window-close", "dialog-warning" } do
    FILES[cue] = { path = "/pack/" .. cue .. ".oga", gain = 1 }
end
config_value = { __shell = { sound_theme = { id = "@test/pack", cues = FILES } } }

local function played()
    local list = {}
    for _, line in execs do list[#list + 1] = line:match("([^/]+)%.oga$") end
    execs = {}
    clock += 10
    return table.concat(list, " ")
end
local function shown(fields)
    local popup = { id = 1, silent = false, dnd = false, urgency = 1, category = "", sound_name = "", sound_file = "" }
    for key, value in fields or {} do popup[key] = value end
    on_service_event({}, { type = "event", interface = "mesh.notifications", name = "PopupShown", payload = popup })
end
local function publish(interface, value, baseline)
    on_service_event({}, { type = "state", interface = interface, state = value, baseline = baseline == true })
end
local function sequence(interface, first, ...)
    publish(interface, first, true)
    for _, value in { ... } do publish(interface, value); clock += 1 end
    return played()
end

start({})
eq(state.available, true); eq(state.theme, "@test/pack"); eq(state.cues[1], "audio-volume-change")

-- Out of the box a popup makes one sound, at the default volume.
shown()
eq(execs[1], "pw-play --media-role Event --volume 0.640 -- /pack/notification.oga")
eq(played(), "notification")
shown({ urgency = 0 }); eq(played(), "notification-low")
shown({ urgency = 2 }); eq(played(), "notification-critical")
shown({ category = "email.arrived" }); eq(played(), "message-new-email")
shown({ category = "im.received" }); eq(played(), "message-new-instant")
shown({ category = "imaginary" }); eq(played(), "notification")
shown({ silent = true }); eq(played(), "")

-- A burst rings once, and one sound does not become many.
for _ = 1, 20 do shown(); clock += 0.03 end
eq(played(), "notification")

-- Application hints are untrusted.
shown({ sound_name = "power-plug" }); eq(played(), "power-plug")
shown({ sound_name = "../../etc/passwd" }); eq(played(), "notification")
shown({ sound_file = "/app/ping.oga" }); eq(played(), "notification")
config_value.app_sound_files = true
shown({ sound_file = "/app/ping.oga" }); eq(played(), "ping")
shown({ sound_file = "/dev/zero" }); eq(played(), "notification")

-- Do-not-disturb.
publish("mesh.notifications", { dnd = true })
shown({ urgency = 2, dnd = true }); eq(played(), "notification-critical")
config_value.critical_in_dnd = false
shown({ urgency = 2, dnd = true }); eq(played(), "")
eq(sequence("mesh.recorder", { recording = false }, { recording = true }), "")
publish("mesh.notifications", { dnd = false })

-- Switches and volume.
config_value.notification_enabled = false
shown(); eq(played(), "")
config_value.notification_enabled = true; config_value.enabled = false
shown(); eq(played(), "")
payload_value = { cue = "notification" }
eq(on_command_play({}).ok, true); eq(played(), "")
eq(on_command_preview({}).ok, true); eq(played(), "notification")
config_value.enabled = true; config_value.volume = 0
shown(); eq(on_command_preview({}).ok, true); eq(played(), "")
config_value.volume = 100

-- States: a baseline is where things stand, a change is what happened.
eq(sequence("mesh.power", { available = true, level = 4, charging = false }), "")
eq(sequence("mesh.power", { available = true, level = 16, charging = false }, { available = true, level = 15, charging = false },
    { available = true, level = 14, charging = false }, { available = true, level = 5, charging = false },
    { available = true, level = 5, charging = true }), "battery-low battery-caution power-plug")
eq(sequence("mesh.power", { available = false, level = 0 }, { available = true, level = 3, charging = false }), "")
eq(sequence("mesh.recorder", { recording = false }, { recording = true }, { recording = false }), "screen-recording-start screen-recording-stop")
local paired = function(on) return { available = true, paired_devices = { { id = "a", connected = on } } } end
eq(sequence("mesh.bluetooth", paired(false), paired(true), paired(false)), "device-added device-removed")
eq(sequence("mesh.session-lock", { phase = "locked", failures = 0 }, { phase = "authenticating", failures = 0 }, { phase = "locked", failures = 1 }), "authentication-error")

-- Interaction and session cues wait for the user to ask for them.
local volume = function(percent) return { available = true, percent = percent, muted = false } end
local windows = function(...) return { windows = { ... } } end
eq(sequence("mesh.audio", volume(40), volume(45)), "")
eq(sequence("mesh.wm", windows(), windows({ id = "1" })), "")
eq(sequence("mesh.session-lock", { phase = "unlocked", failures = 0 }, { phase = "locked", failures = 0 }), "")
config_value.feedback_enabled = true; config_value.window_enabled = true; config_value.session_enabled = true
eq(sequence("mesh.audio", volume(40), volume(45), volume(45)), "audio-volume-change")
eq(sequence("mesh.wm", windows(), windows({ id = "1" }), windows()), "window-new window-close")
eq(sequence("mesh.session-lock", { phase = "unlocked", failures = 0 }, { phase = "locked", failures = 0 }, { phase = "unlocked", failures = 0 }),
    "desktop-screen-lock desktop-screen-unlock")

-- A new theme replaces the table; a failing player is reported to the caller.
config_value.__shell.sound_theme = { id = "@test/other", cues = { bell = { path = "/other/bell.oga", gain = 0.5 } } }
on_poll({})
eq(state.theme, "@test/other"); eq(#state.cues, 1)
eq(on_command_play({}).ok, false)
payload_value = { cue = "bell" }
on_exec = function() return { success = false, stderr = "no device" } end
eq(on_command_play({}).error, "no device")
eq(execs[1], "pw-play --media-role Event --volume 0.500 -- /other/bell.oga")

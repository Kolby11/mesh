-- Plays desktop cues through PipeWire. Core resolves the sound theme and hands
-- over each cue's file and gain in `__shell.sound_theme`; this provider decides
-- when a cue plays. It observes the services that cause cues, so a sound does
-- not depend on which shell surface is on screen.

local PLAYER = "pw-play"
local MAX_PLAYERS = 3
-- A burst of cues is thinned to BUCKET at once and one more every REFILL s.
local BUCKET, REFILL = 4, 0.5
-- The same cue at most this often; popups of one application come in bursts.
local CUE_GAP, POPUP_GAP = 0.12, 0.8

local CATEGORY = {
    ["phone-incoming-call"] = "notification",
    ["audio-volume-change"] = "feedback",
    ["brightness-change"] = "feedback",
    ["button-pressed"] = "feedback",
    ["trash-empty"] = "feedback",
    ["screen-capture"] = "device",
    ["camera-shutter"] = "device",
}
local CATEGORY_PREFIX = {
    { "notification", "notification" }, { "message", "notification" },
    { "device-", "device" }, { "network-", "device" }, { "power-", "device" },
    { "screen-recording", "device" }, { "desktop-", "session" }, { "service-", "session" },
    { "window-", "window" }, { "menu-", "window" },
}
local ENABLED_BY_DEFAULT = {
    notification = true, alert = true, device = true, session = false, feedback = false, window = false,
}
-- What do-not-disturb silences besides popups.
local QUIET = { notification = true, device = true, window = true }

state = { available = false, theme = "", cues = mesh.json.decode("[]") }

local cues = {}
local seen = {}
local dnd = false
local players = 0
local tokens, refilled_at = BUCKET, nil
local played_at = {}

local function config()
    local value = mesh.config()
    return type(value) == "table" and value or {}
end

local function category_of(cue)
    if CATEGORY[cue] then return CATEGORY[cue] end
    for _, rule in CATEGORY_PREFIX do
        if cue:sub(1, #rule[1]) == rule[1] then return rule[2] end
    end
    return "alert"
end

local function refresh()
    local shell = config().__shell
    local theme = type(shell) == "table" and shell.sound_theme
    theme = type(theme) == "table" and theme or {}
    cues = type(theme.cues) == "table" and theme.cues or {}
    local names = mesh.json.decode("[]")
    for name in cues do names[#names + 1] = name end
    table.sort(names)
    state = { available = #names > 0, theme = tostring(theme.id or ""), cues = names }
end

local function volume_gain(settings)
    local volume = math.clamp(tonumber(settings.volume) or 80, 0, 100) / 100
    return volume * volume
end

local function player_arguments(path, gain)
    return { "--media-role", "Event", "--volume", string.format("%.3f", gain), "--", path }
end

local function run_player(path, gain)
    players += 1
    local ok, result = pcall(mesh.exec, PLAYER, player_arguments(path, gain))
    players -= 1
    if ok and result.success then return true, "" end
    local message = ok and result.stderr or tostring(result)
    return false, message ~= "" and message or "Sound playback failed"
end

local function take_turn(key, gap)
    local now = os.clock()
    if played_at[key] and now - played_at[key] < gap then return false end
    if refilled_at then tokens = math.min(BUCKET, tokens + (now - refilled_at) / REFILL) end
    refilled_at = now
    if tokens < 1 or players >= MAX_PLAYERS then return false end
    tokens -= 1
    played_at[key] = now
    return true
end

local function category_allowed(settings, category)
    if settings.enabled == false then return false end
    local choice = settings[category .. "_enabled"]
    if choice == nil then return ENABLED_BY_DEFAULT[category] end
    return choice == true
end

-- The file and gain to play for a cue now, or nil when it stays silent.
local function admit(cue, options)
    options = options or {}
    local settings = config()
    local category = options.category or category_of(cue)
    if not category_allowed(settings, category) then return nil end
    if dnd and not options.passes_dnd and (QUIET[category] or cue == "battery-low") then return nil end
    local sound = options.sound or cues[cue]
    local gain = sound and volume_gain(settings) * (tonumber(sound.gain) or 1) or 0
    if gain <= 0 or not take_turn(options.key or cue, options.gap or CUE_GAP) then return nil end
    return sound.path, gain
end

-- Off the observer callback, which must return before the next one is delivered.
local function play_later(cue, options)
    local path, gain = admit(cue, options)
    if not path then return end
    task.spawn(function()
        local ok, message = run_player(path, gain)
        if not ok then mesh.log.warn("sound " .. cue .. ": " .. message) end
    end)
end

-- https://specifications.freedesktop.org/notification-spec, categories.
local POPUP_CATEGORY = {
    { "email", "message-new-email" }, { "im", "message-new-instant" }, { "call", "phone-incoming-call" },
    { "device.added", "device-added" }, { "device.removed", "device-removed" }, { "device.error", "dialog-error" },
    { "network.connected", "network-connectivity-established" },
    { "network.disconnected", "network-connectivity-lost" }, { "network.error", "dialog-error" },
    { "transfer.complete", "complete-download" }, { "transfer.error", "dialog-error" },
}

local function popup_cue(popup)
    if (tonumber(popup.urgency) or 1) >= 2 then return "notification-critical" end
    local category = tostring(popup.category or "")
    for _, rule in POPUP_CATEGORY do
        if category == rule[1] or category:sub(1, #rule[1] + 1) == rule[1] .. "." then return rule[2] end
    end
    return tonumber(popup.urgency) == 0 and "notification-low" or "notification"
end

-- Hints come from any application: a name must be one the theme resolves, and
-- a file plays only when the user allows it and core accepts it.
local function hinted_sound(popup)
    local file = tostring(popup.sound_file or "")
    if file ~= "" and config().app_sound_files == true then
        local path = mesh.check_sound_file(file)
        if path then return { path = path, gain = 1 } end
    end
    return cues[tostring(popup.sound_name or "")]
end

local function on_popup(popup)
    if popup.silent == true then return end
    local critical = (tonumber(popup.urgency) or 1) >= 2
    if (popup.dnd == true or dnd) and not (critical and config().critical_in_dnd ~= false) then return end
    play_later(popup_cue(popup), {
        category = "notification",
        sound = hinted_sound(popup),
        key = critical and "popup-critical" or "popup",
        gap = POPUP_GAP,
        passes_dnd = true,
    })
end

local changes = {}

changes["mesh.audio"] = function(was, now)
    if not (was.available and now.available) or now.muted then return end
    if was.muted or math.abs((now.percent or 0) - (was.percent or 0)) >= 0.5 then play_later("audio-volume-change") end
end

changes["mesh.brightness"] = function(was, now)
    if was.available and now.available and math.abs((now.level or 0) - (was.level or 0)) >= 0.5 then
        play_later("brightness-change")
    end
end

changes["mesh.power"] = function(was, now)
    if not (was.available and now.available) then return end
    if was.charging ~= now.charging then play_later(now.charging and "power-plug" or "power-unplug") end
    if now.charging then return end
    local settings = config()
    local critical = tonumber(settings.battery_critical_level) or 5
    local low = math.max(critical, tonumber(settings.battery_low_level) or 15)
    local function fell_to(level) return was.level > level and now.level <= level end
    if fell_to(critical) then
        play_later("battery-caution")
    elseif fell_to(low) then
        play_later("battery-low")
    end
end

local function connected(devices)
    local ids = {}
    for _, device in type(devices) == "table" and devices or {} do
        if device.connected then ids[device.id] = true end
    end
    return ids
end

-- 1 when `now` holds something `was` did not, -1 for the reverse, else 0.
local function arrivals(was, now)
    for id in now do if not was[id] then return 1 end end
    for id in was do if not now[id] then return -1 end end
    return 0
end

changes["mesh.bluetooth"] = function(was, now)
    if not (was.available and now.available) then return end
    local change = arrivals(connected(was.paired_devices), connected(now.paired_devices))
    if change ~= 0 then play_later(change > 0 and "device-added" or "device-removed") end
end

changes["mesh.recorder"] = function(was, now)
    if (was.recording == true) ~= (now.recording == true) then
        play_later(now.recording and "screen-recording-start" or "screen-recording-stop")
    end
end

local HELD = { locked = true, authenticating = true }

changes["mesh.session-lock"] = function(was, now)
    if (now.failures or 0) > (was.failures or 0) then
        play_later("authentication-error")
    elseif HELD[now.phase] and not HELD[was.phase] then
        play_later("desktop-screen-lock")
    elseif now.phase == "unlocked" and HELD[was.phase] then
        play_later("desktop-screen-unlock")
    end
end

changes["mesh.wm"] = function(was, now)
    if not category_allowed(config(), "window") then return end
    if type(was.windows) ~= "table" or type(now.windows) ~= "table" then return end
    local before, after = {}, {}
    for _, window in was.windows do before[window.id] = true end
    for _, window in now.windows do after[window.id] = true end
    local change = arrivals(before, after)
    if change ~= 0 then play_later(change > 0 and "window-new" or "window-close") end
end

function start(self)
    refresh()
end

-- Runs after a settings change, which is how a new sound theme arrives.
function on_poll(self)
    refresh()
end

function on_service_event(self, event)
    if event.type == "event" then
        if event.interface == "mesh.notifications" and event.name == "PopupShown" then on_popup(event.payload) end
        return
    end
    local previous = seen[event.interface]
    seen[event.interface] = event.state
    if event.interface == "mesh.notifications" then dnd = event.state.dnd == true end
    local react = changes[event.interface]
    if react and previous and not event.baseline then react(previous, event.state) end
end

function on_command_play(self)
    local cue = tostring(mesh.service.payload().cue or "")
    if not cues[cue] then return { ok = false, error = "No sound for this cue" } end
    local path, gain = admit(cue)
    if not path then return { ok = true, error = "" } end
    local ok, message = run_player(path, gain)
    return { ok = ok, error = message }
end

-- The user asked to hear this cue, so only the volume applies.
function on_command_preview(self)
    local sound = cues[tostring(mesh.service.payload().cue or "")]
    if not sound then return { ok = false, error = "No sound for this cue" } end
    local gain = volume_gain(config()) * (tonumber(sound.gain) or 1)
    if gain <= 0 or players >= MAX_PLAYERS then return { ok = true, error = "" } end
    local ok, message = run_player(sound.path, gain)
    return { ok = ok, error = message }
end

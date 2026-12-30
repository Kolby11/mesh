-- Desktop notification daemon (freedesktop Desktop Notifications 1.2).
--
-- The host owns the bus name and validates call signatures; this provider
-- answers Notify/CloseNotification/GetCapabilities/GetServerInformation and
-- keeps the open list. A popup that times out stays listed until dismissed,
-- like a notification centre; NotificationClosed is sent when it leaves the list.

local SERVICE = {
    name = "org.freedesktop.Notifications",
    path = "/org/freedesktop/Notifications",
    interface = "org.freedesktop.Notifications",
    methods = {
        Notify = { ["in"] = "susssasa{sv}i", out = "u" },
        CloseNotification = { ["in"] = "u" },
        GetCapabilities = { out = "as" },
        GetServerInformation = { out = "ssss" },
    },
    signals = {
        NotificationClosed = "uu",
        ActionInvoked = "us",
    },
}

-- NotificationClosed reasons.
local EXPIRED, DISMISSED, CLOSED_BY_CALL = 1, 2, 3

local SWEEP_MS = 500
-- A snooze alone has one known end, up to a day away.
local SNOOZE_POLL_MS = 60000

state = {
    available = false, notifications = {}, dnd = false, dnd_until = 0,
    group_by_app = false, banner_content = "show", lock_screen_content = "count", max_popups = 3,
}

local service = nil
local next_id = 1
-- id -> unix time in ms at which the popup hides; nil for no deadline.
local popup_deadline = {}

local function settings()
    local ok, config = pcall(mesh.config)
    if not ok or type(config) ~= "table" then
        config = { banner_content = "hide", lock_screen_content = "hide" }
    end
    local banner, lock = config.banner_content, config.lock_screen_content
    state.group_by_app = config.group_by_app == true
    state.max_popups = math.max(1, math.floor(tonumber(config.max_popups) or 3))
    state.banner_content = (banner == nil or banner == "show") and "show" or banner == "app" and "app" or "hide"
    state.lock_screen_content = (lock == nil or lock == "count") and "count" or lock == "show" and "show" or "hide"
    return config
end

-- A settings commit requests one poll even while periodic polling is off.
local sweep_ms = nil
local function schedule_sweep()
    local wanted = 0
    if service ~= nil and next(popup_deadline) ~= nil then
        wanted = SWEEP_MS
    elseif service ~= nil and state.dnd_until > 0 then
        wanted = math.clamp((state.dnd_until - os.time()) * 1000, SWEEP_MS, SNOOZE_POLL_MS)
    end
    if wanted ~= sweep_ms then
        sweep_ms = wanted
        mesh.service.set_poll_interval(wanted)
    end
end

local function now_ms()
    return os.time() * 1000
end

-- Body fields arrive as {signature, value} records; nested variants too.
local function plain(field)
    if type(field) == "table" and field.signature ~= nil and field.value ~= nil then
        return plain(field.value)
    end
    return field
end

-- Any local app can send megabytes, which every notification view would lay out.
local MAX_SUMMARY, MAX_BODY, MAX_ACTIONS = 512, 8192, 16

local function bounded(text, limit)
    text = tostring(text or "")
    if #text <= limit then return text end
    text = text:sub(1, limit)
    -- The cut can land inside a multi-byte character.
    for _ = 1, 3 do
        if utf8.len(text) then break end
        text = text:sub(1, -2)
    end
    return text .. "…"
end

local ENTITIES = { amp = "&", lt = "<", gt = ">", quot = "\"", apos = "'" }

local function strip_markup(text)
    text = tostring(text or ""):gsub("<[^>]*>", "")
    return (text:gsub("&(%a+);", function(name)
        return ENTITIES[name] or ("&" .. name .. ";")
    end))
end

local function local_path(value)
    value = tostring(value or "")
    local path = value:match("^file://(.+)$") or value
    return path:sub(1, 1) == "/" and path or ""
end

-- The image-data hint is (iiibiiay): width, height, rowstride, has_alpha,
-- bits_per_sample, channels, data. Older senders use image_data or icon_data.
local function image_data(hints)
    local raw = plain(hints["image-data"] or hints.image_data or hints.icon_data)
    if type(raw) ~= "table" then
        return nil
    end
    local width, height, stride = plain(raw[1]), plain(raw[2]), plain(raw[3])
    local alpha, bits, channels, bytes = plain(raw[4]), plain(raw[5]), plain(raw[6]), plain(raw[7])
    if bits ~= 8 or type(bytes) ~= "table" then
        return nil
    end
    local mime = if alpha and channels == 4 then "image/x-mesh-rgba8"
        elseif not alpha and channels == 3 then "image/x-mesh-rgb8"
        else nil
    if not mime then
        return nil
    end
    local ok, handle = pcall(mesh.blob.put, bytes, mime, { width = width, height = height, stride = stride })
    return ok and handle or nil
end

local function find(id)
    for index, notification in state.notifications do
        if notification.id == id then
            return index, notification
        end
    end
    return nil, nil
end

-- Text an application put in a hint, or "" when it is not a short string.
local function hint_text(value, limit)
    value = plain(value)
    return type(value) == "string" and #value <= limit and value or ""
end

local function without(id)
    local list = {}
    for _, notification in state.notifications do
        if notification.id ~= id then
            list[#list + 1] = notification
        end
    end
    return list
end

local function close(id, reason)
    if not find(id) then
        return false
    end
    popup_deadline[id] = nil
    state.notifications = without(id)
    schedule_sweep()
    if service then
        mesh.dbus_emit(service, "NotificationClosed", { id, reason })
    end
    return true
end

local function expire_snooze()
    if state.dnd_until > 0 and os.time() >= state.dnd_until then
        state.dnd = false
        state.dnd_until = 0
    end
end

local function notify(args)
    expire_snooze()
    local config = settings()
    local app_name = bounded(plain(args[1]), MAX_SUMMARY)
    local replaces = plain(args[2]) or 0
    local app_icon = plain(args[3]) or ""
    local summary = plain(args[4]) or ""
    local body = plain(args[5]) or ""
    local raw_actions = plain(args[6]) or {}
    local hints = plain(args[7]) or {}
    local timeout = plain(args[8]) or -1

    local id = replaces
    local fresh = id == 0 or not find(id)
    if fresh then
        id = next_id
        next_id += 1
    end

    local actions = {}
    for index = 1, math.min(#raw_actions - 1, MAX_ACTIONS * 2), 2 do
        actions[#actions + 1] = { key = tostring(raw_actions[index]), label = bounded(raw_actions[index + 1], MAX_SUMMARY) }
    end

    local urgency = tonumber(plain(hints.urgency)) or 1
    local image = local_path(plain(hints["image-path"]) or plain(hints.image_path) or "")
    local icon = local_path(app_icon)
    if icon == "" then
        icon = app_icon
    end

    local muted_app = false
    for muted in tostring(config.muted_apps or ""):gmatch("[^,]+") do
        if muted:gsub("^%s+", ""):gsub("%s+$", "") == tostring(app_name) then muted_app = true; break end
    end
    local popup = not (state.dnd or muted_app) or urgency >= 2
    local notification = {
        id = id,
        app_name = tostring(app_name),
        app_icon = tostring(icon),
        image = image,
        image_data = image_data(hints),
        summary = strip_markup(bounded(summary, MAX_SUMMARY)),
        body = strip_markup(bounded(body, MAX_BODY)),
        urgency = urgency,
        actions = actions,
        time = os.time(),
        popup = popup,
    }

    local list = { notification }
    for _, existing in without(id) do
        list[#list + 1] = existing
    end
    local limit = math.max(1, math.floor(tonumber(config.history) or 50))
    for index = #list, limit + 1, -1 do
        popup_deadline[list[index].id] = nil
        if service then
            mesh.dbus_emit(service, "NotificationClosed", { list[index].id, EXPIRED })
        end
        table.remove(list, index)
    end
    local shown = 0
    for index, item in ipairs(list) do
        if item.popup then
            shown = shown + 1
            if shown > state.max_popups then
                local hidden = {}
                for key, value in item do hidden[key] = value end
                hidden.popup = false
                list[index] = hidden
                popup_deadline[item.id] = nil
            end
        end
    end
    state.notifications = list

    popup_deadline[id] = nil
    if popup and timeout ~= 0 and not (timeout < 0 and urgency >= 2) then
        local seconds = tonumber(config.timeout_seconds) or 6
        local ms = timeout > 0 and timeout or seconds * 1000
        popup_deadline[id] = now_ms() + ms
    end
    schedule_sweep()
    if not (fresh and popup) then return id end
    return id, {
        id = id,
        silent = muted_app or plain(hints["suppress-sound"]) == true,
        dnd = state.dnd,
        urgency = urgency,
        category = hint_text(hints.category, 64),
        sound_name = hint_text(hints["sound-name"], 64),
        sound_file = hint_text(hints["sound-file"], 4096),
    }
end

local function set_popup(id, popup)
    local index, notification = find(id)
    if not index or notification.popup == popup then
        return
    end
    local list = table.clone(state.notifications)
    local updated = table.clone(notification)
    updated.popup = popup
    list[index] = updated
    state.notifications = list
end

local function handle_call(self, call)
    local args = call.body or {}
    if call.member == "Notify" then
        local id, shown = notify(args)
        mesh.dbus_reply(service, call.id, { id })
        if shown then self.PopupShown:fire(shown) end
    elseif call.member == "CloseNotification" then
        close(plain(args[1]) or 0, CLOSED_BY_CALL)
        mesh.dbus_reply(service, call.id, {})
    elseif call.member == "GetCapabilities" then
        mesh.dbus_reply(service, call.id, { { "body", "actions", "icon-static", "persistence", "sound" } })
    elseif call.member == "GetServerInformation" then
        mesh.dbus_reply(service, call.id, { "MESH", "MESH", "0.1.0", "1.2" })
    else
        mesh.dbus_reply_error(service, call.id, "org.freedesktop.DBus.Error.UnknownMethod", call.member)
    end
end

function start(self)
    local config = settings()
    service = mesh.dbus_serve("session", {
        name = SERVICE.name,
        path = SERVICE.path,
        interface = SERVICE.interface,
        methods = SERVICE.methods,
        signals = SERVICE.signals,
        replace = config.replace_daemon == true,
    })
    schedule_sweep()
    if not service then
        mesh.log.warn("org.freedesktop.Notifications could not be served")
        return
    end
end

function on_stream_event(self, event)
    if not service or event.stream.id ~= service.id then
        return
    end
    if event.type == "started" then
        state.available = true
    elseif event.type == "line" then
        local ok, call = pcall(mesh.json.decode, event.line)
        if ok and type(call) == "table" and call.type == "call" then
            handle_call(self, call)
        end
    elseif event.type == "failed" then
        mesh.log.warn("notification daemon stopped: " .. tostring(event.error or ""))
    elseif event.type == "exited" then
        service = nil
        state.available = false
        schedule_sweep()
    end
end

function on_poll(self)
    settings()
    expire_snooze()
    local current = now_ms()
    for id, deadline in popup_deadline do
        if current >= deadline then
            popup_deadline[id] = nil
            set_popup(id, false)
        end
    end
    schedule_sweep()
end

function on_command_dismiss(self)
    local id = tonumber(mesh.service.payload().id) or 0
    if not close(id, DISMISSED) then
        return { ok = false, error = "no notification " .. id }
    end
    return { ok = true }
end

function on_command_hide_popup(self)
    local id = tonumber(mesh.service.payload().id) or 0
    popup_deadline[id] = nil
    set_popup(id, false)
    schedule_sweep()
    return { ok = true }
end

function on_command_invoke(self)
    local payload = mesh.service.payload()
    local id = tonumber(payload.id) or 0
    local action = tostring(payload.action or "default")
    if not find(id) then
        return { ok = false, error = "no notification " .. id }
    end
    if service then
        mesh.dbus_emit(service, "ActionInvoked", { id, action })
    end
    close(id, DISMISSED)
    return { ok = true }
end

function on_command_clear(self)
    for _, notification in table.clone(state.notifications) do
        close(notification.id, DISMISSED)
    end
    return { ok = true }
end

function on_command_set_dnd(self)
    state.dnd = mesh.service.payload().enabled == true
    state.dnd_until = 0
    schedule_sweep()
    return { ok = true }
end

function on_command_snooze(self)
    local minutes = mesh.service.payload().minutes
    if type(minutes) ~= "number" or minutes ~= math.floor(minutes) or minutes < 1 or minutes > 1440 then
        return { ok = false, error = "Duration must be a whole number from 1 to 1440 minutes" }
    end
    state.dnd_until = os.time() + minutes * 60
    state.dnd = true
    schedule_sweep()
    return { ok = true }
end

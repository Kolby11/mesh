-- Presentation model for `mesh.notifications`. It is evaluated once per
-- consuming component, with that component's interface declaration and grants,
-- so it holds no state of its own: every function reads the service when
-- called. A view makes a reader reactive by assigning it to a global:
--     inbox = computed(notifications.status)
local model = {}

local found, notifications = pcall(require, "mesh.notifications@>=1.0")
if not found then
    notifications = nil
end

local MAX_SNOOZE_MINUTES = 1440

local function ready()
    return notifications ~= nil and notifications.available == true
end

local function finite(value)
    local number = tonumber(value)
    if number == nil or number ~= number or number == math.huge or number == -math.huge then
        return nil
    end
    return number
end

local function finite_int(value)
    local number = finite(value)
    if number == nil then
        return nil
    end
    return math.floor(number)
end

local function non_negative(value)
    local number = finite(value)
    if number == nil or number < 0 then
        return 0
    end
    return number
end

local function positive_int(value)
    local number = finite(value)
    if number == nil or number < 1 then
        return nil
    end
    return math.floor(number)
end

local function normalize_urgency(value)
    local number = finite(value)
    if number == nil then
        return 1
    end
    return math.clamp(math.floor(number + 0.5), 0, 2)
end

local function normalize_notification(item, max_actions)
    local actions, default_action = {}, nil
    if type(item.actions) == "table" then
        for _, action in item.actions do
            if type(action) == "table" and type(action.key) == "string" and action.key ~= "" then
                if action.key == "default" then
                    default_action = "default"
                elseif max_actions == nil or #actions < max_actions then
                    actions[#actions + 1] = {
                        key = action.key,
                        label = type(action.label) == "string" and action.label or "",
                    }
                end
            end
        end
    end
    local app_icon = type(item.app_icon) == "string" and item.app_icon or ""
    local icon_is_path = string.sub(app_icon, 1, 1) == "/"
    local image = type(item.image) == "string" and item.image or ""
    local image_path = string.sub(image, 1, 1) == "/" and image or ""
    local urgency = normalize_urgency(item.urgency)
    local id_num = finite_int(item.id)
    return {
        id = id_num ~= nil and id_num or 0,
        app_name = type(item.app_name) == "string" and item.app_name or "",
        app_icon = app_icon,
        icon_path = icon_is_path and app_icon or "",
        icon_name = (app_icon ~= "" and not icon_is_path) and app_icon or "notifications",
        image = image,
        image_data = item.image_data,
        picture = item.image_data or image_path,
        summary = type(item.summary) == "string" and item.summary or "",
        body = type(item.body) == "string" and item.body or "",
        urgency = urgency,
        critical = urgency == 2,
        popup = item.popup == true,
        time = non_negative(item.time),
        actions = actions,
        has_actions = #actions > 0,
        default_action = default_action,
    }
end

-- Overall notification status.
--   available     whether a notifications service is serving state
--   dnd           whether Do Not Disturb is active
--   dnd_until     Unix timestamp when timed DND ends, or 0
--   count         total open notifications
--   popup_count   notifications currently flagged as popups
--   count_text    count as string capped at "99+"; "" when unavailable
--   has_unread    whether `count > 0`
--   has_critical  whether any open notification has urgency == 2
--   state         "unavailable", "dnd", "critical", "unread" or "empty"
--   icon          "notifications-disabled" while DND is on, else "notifications"
function model.status()
    if not ready() then
        return {
            available = false,
            dnd = false,
            dnd_until = 0,
            count = 0,
            popup_count = 0,
            count_text = "",
            has_unread = false,
            has_critical = false,
            state = "unavailable",
            icon = "notifications",
        }
    end
    local dnd = notifications.dnd == true
    local dnd_until = math.floor(non_negative(notifications.dnd_until))
    local raw = type(notifications.notifications) == "table" and notifications.notifications or {}
    local count = 0
    local popup_count = 0
    local has_critical = false
    for _, item in raw do
        if type(item) == "table" then
            count += 1
            if item.popup == true then
                popup_count += 1
            end
            if normalize_urgency(item.urgency) == 2 then
                has_critical = true
            end
        end
    end
    local state = if dnd then "dnd" elseif has_critical then "critical" elseif count > 0 then "unread" else "empty"
    return {
        available = true,
        dnd = dnd,
        dnd_until = dnd_until,
        count = count,
        popup_count = popup_count,
        count_text = count > 99 and "99+" or tostring(count),
        has_unread = count > 0,
        has_critical = has_critical,
        state = state,
        icon = dnd and "notifications-disabled" or "notifications",
    }
end

-- Normalized open notifications, newest first; empty when unavailable.
--   opts.popup_only   when true, returns only notifications with `popup == true`
--   opts.limit        optional maximum number of entries to return
--   opts.max_actions  optional cap on non-default action buttons per entry
function model.list(opts)
    local items = {}
    if not ready() or type(notifications.notifications) ~= "table" then
        return items
    end
    local popup_only = type(opts) == "table" and opts.popup_only == true
    local cap = nil
    if type(opts) == "table" and opts.limit ~= nil then
        local n = finite(opts.limit)
        if n == nil or n <= 0 then
            return items
        end
        cap = math.floor(n)
    end
    local max_actions = type(opts) == "table" and positive_int(opts.max_actions) or nil
    for _, item in notifications.notifications do
        if cap ~= nil and #items >= cap then
            break
        end
        if type(item) == "table" and (not popup_only or item.popup == true) then
            items[#items + 1] = normalize_notification(item, max_actions)
        end
    end
    return items
end

-- Subscribe to `PopupShown` events; returns the unsubscribe handle or nil
-- when the service exposes no event channel or `cb` is not a function.
function model.on_popup_shown(cb)
    if type(cb) ~= "function" or notifications == nil or notifications.PopupShown == nil then
        return nil
    end
    return notifications.PopupShown:on(function(event)
        local payload = type(event) == "table" and event or {}
        local id = finite_int(payload.id)
        cb({
            id = id ~= nil and id or 0,
            silent = payload.silent == true,
        })
    end)
end

-- Actions do nothing while the service is unavailable, and return whether
-- they reached it.

function model.set_dnd(enabled)
    if not ready() then
        return false
    end
    notifications.set_dnd(enabled == true)
    return true
end

-- Same as `set_dnd`, returning the underlying service call handle (or nil when
-- unavailable) for callers that await completion status.
function model.set_dnd_async(enabled)
    if not ready() then
        return nil
    end
    return notifications.set_dnd(enabled == true)
end

function model.toggle_dnd()
    if not ready() then
        return false
    end
    notifications.set_dnd(not (notifications.dnd == true))
    return true
end

function model.dismiss(id)
    local target = finite_int(id)
    if target == nil or not ready() then
        return false
    end
    notifications.dismiss(target)
    return true
end

function model.invoke(id, action)
    local target = finite_int(id)
    if target == nil or type(action) ~= "string" or action == "" or not ready() then
        return false
    end
    notifications.invoke(target, action)
    return true
end

function model.hide_popup(id)
    local target = finite_int(id)
    if target == nil or not ready() then
        return false
    end
    notifications.hide_popup(target)
    return true
end

function model.clear()
    if not ready() then
        return false
    end
    notifications.clear()
    return true
end

-- Enable timed Do Not Disturb for `minutes` (whole minutes in 1..1440).
function model.snooze(minutes)
    local value = finite(minutes)
    if value == nil or value < 1 or not ready() then
        return false
    end
    notifications.snooze(math.clamp(math.floor(value + 0.5), 1, MAX_SNOOZE_MINUTES))
    return true
end

return model

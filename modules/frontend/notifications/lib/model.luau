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

-- Older providers expose neither field. Unrecognized values never opt in
-- to showing message text.
function model.policy()
    local banner, lock, grouped
    if ready() then
        banner, lock, grouped = notifications.banner_content, notifications.lock_screen_content, notifications.group_by_app
    end
    return {
        group_by_app = grouped == true,
        max_popups = ready() and positive_int(notifications.max_popups) or 4,
        banner_content = (banner == nil or banner == "show") and "show" or banner == "app" and "app" or "hide",
        lock_screen_content = (lock == nil or lock == "count") and "count" or lock == "show" and "show" or "hide",
    }
end

function model.app_label(item, fallback)
    if item.app_name == "" then return fallback or "" end
    if not item.group_count then return item.app_name end
    return string.format("%s · %d/%d", item.app_name, item.group_index, item.group_count)
end

local function normalize_notification(item, max_actions, privacy)
    if privacy ~= "show" then
        -- Construct a fresh allowlist. Icons, images, action labels and the
        -- accessibility tree can otherwise disclose the sender or message.
        item = {
            id = item.id, time = item.time, popup = item.popup,
            app_name = privacy == "app" and item.app_name or "",
        }
    end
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
        redacted = privacy ~= "show" or nil,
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

-- Returns only the lock widget's allowed data. An application-supplied
-- title must stay on one line and cannot reverse surrounding prompt text.
function model.lock_preview()
    local policy = model.policy().lock_screen_content
    local preview = { count = 0, title = "" }
    if not ready() or policy == "hide" or type(notifications.notifications) ~= "table" then
        return preview
    end
    for _, item in notifications.notifications do
        if type(item) == "table" then
            preview.count += 1
            if policy == "show" and preview.count == 1 and type(item.summary) == "string" then
                local title = item.summary:gsub("%c", " "):gsub("\226\128[\168-\174]", ""):gsub("\226\129[\166-\169]", "")
                local cut = utf8.offset(title, 97)
                preview.title = cut and cut <= #title and (title:sub(1, cut - 1) .. "…") or title
            end
        end
    end
    return preview
end

-- Group by first appearance without losing the newest-first order within
-- each app. Unnamed senders may be unrelated and always stand alone.
local function grouped_items(raw, popup_only)
    local groups, by_app = {}, {}
    for _, item in raw do
        if type(item) == "table" and (not popup_only or item.popup == true) then
            local key = type(item.app_name) == "string" and item.app_name:match("^%s*(.-)%s*$"):lower() or ""
            local group = by_app[key]
            if not group then
                group = {}
                groups[#groups + 1] = group
                if key ~= "" then by_app[key] = group end
            end
            group[#group + 1] = item
        end
    end
    return groups
end

-- Normalized open notifications, newest group first; empty when unavailable.
--   opts.popup_only   when true, returns only notifications with `popup == true`
--   opts.preview      apply banner privacy to an ambient preview (always on for popups)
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
    local policy = model.policy()
    local preview = popup_only or type(opts) == "table" and opts.preview == true
    local privacy = preview and policy.banner_content or "show"
    if policy.group_by_app and privacy ~= "hide" then
        for _, group in grouped_items(notifications.notifications, popup_only) do
            for index, item in group do
                if cap ~= nil and #items >= cap then return items end
                local entry = normalize_notification(item, max_actions, privacy)
                if #group > 1 then
                    entry.group_count = #group
                    entry.group_index = index
                end
                items[#items + 1] = entry
            end
        end
        return items
    end
    for _, item in notifications.notifications do
        if cap ~= nil and #items >= cap then
            break
        end
        if type(item) == "table" and (not popup_only or item.popup == true) then
            items[#items + 1] = normalize_notification(item, max_actions, privacy)
        end
    end
    return items
end

-- Persistent desktop widgets share banner privacy. A single-line widget
-- can put the permitted sender in the title instead of a separate app row.
function model.previews(limit, hidden_label, single_line)
    local entries = model.list({ preview = true, limit = limit })
    for _, entry in entries do
        if entry.redacted then
            entry.summary = single_line and entry.app_name ~= "" and entry.app_name or hidden_label
        end
    end
    return entries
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

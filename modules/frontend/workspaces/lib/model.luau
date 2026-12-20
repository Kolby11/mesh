-- Presentation model for `mesh.wm`. It is evaluated once per consuming
-- component, with that component's interface declaration and grants, so it
-- holds no state of its own: every function reads the service when called.
-- A view makes a reader reactive by assigning it to a global:
--     items = computed(workspaces.list)
local model = {}

local found, wm = pcall(require, "mesh.wm@>=1.0")
if not found then
    wm = nil
end

local function ready()
    return wm ~= nil and wm.available == true
end

local function finite(value)
    local number = tonumber(value)
    if number == nil or number ~= number or number == math.huge or number == -math.huge then
        return nil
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

local function non_negative_int(value)
    local number = finite(value)
    if number == nil or number <= 0 then
        return 0
    end
    return math.floor(number)
end

local function truncate_utf8(text, max_chars)
    local limit = positive_int(max_chars)
    if limit == nil or text == "" then
        return text
    end
    local length = utf8.len(text)
    if length ~= nil then
        if length <= limit then
            return text
        end
        if limit == 1 then
            return "…"
        end
        local boundary = utf8.offset(text, limit)
        if boundary == nil then
            return text
        end
        return string.sub(text, 1, boundary - 1) .. "…"
    end
    if #text <= limit then
        return text
    end
    if limit == 1 then
        return "…"
    end
    return string.sub(text, 1, limit - 1) .. "…"
end

local function normalize_workspace(entry, id, slot, active_id, is_ready)
    local name = type(entry) == "table" and type(entry.name) == "string" and entry.name or ""
    local windows = type(entry) == "table" and non_negative_int(entry.windows) or 0
    local active = is_ready and id == active_id
    local focused = if type(entry) == "table" and entry.focused ~= nil then entry.focused == true else active
    local visible = if type(entry) == "table" and entry.visible ~= nil then entry.visible == true else active
    local index = if type(entry) == "table" then finite(entry.index) else nil
    return {
        id = id,
        name = name,
        label = name ~= "" and name or tostring(id),
        slot = slot,
        windows = windows,
        occupied = windows > 0,
        active = active,
        focused = focused,
        visible = visible,
        urgent = type(entry) == "table" and entry.urgent == true,
        output = type(entry) == "table" and type(entry.output) == "string" and entry.output or "",
        index = index ~= nil and math.floor(index) or slot,
    }
end

-- Overall window-manager status.
--   available  whether a window manager service is serving state
--   state      "unavailable" or "ready"
--   active     provider-local ID of the active workspace; 0 when unavailable
--   count      number of reported workspaces
--   occupied   number of reported workspaces with at least one window
function model.status()
    if not ready() then
        return {
            available = false,
            state = "unavailable",
            active = 0,
            count = 0,
            occupied = 0,
        }
    end
    local raw = type(wm.workspaces) == "table" and wm.workspaces or {}
    local occupied = 0
    for _, workspace in raw do
        if type(workspace) == "table" and non_negative_int(workspace.windows) > 0 then
            occupied += 1
        end
    end
    local active_id = finite(wm.active_workspace)
    return {
        available = true,
        state = "ready",
        active = active_id ~= nil and math.floor(active_id) or 0,
        count = #raw,
        occupied = occupied,
    }
end

-- Normalized workspaces for dynamic or fixed-slot strips.
--   opts.min_slots  when set, builds contiguous numbered slots 1..highest
--                   (at least `min_slots`) even while the service is
--                   unavailable, merging live workspace data by ID
--   opts.max_slots  caps the number of returned slots (or highest slot ID
--                   when `min_slots` is set)
-- Each item contains:
--   id, name, label, slot, windows, occupied, active, focused, visible,
--   urgent, output, index
function model.list(opts)
    local is_ready = ready()
    local min_slots = type(opts) == "table" and positive_int(opts.min_slots) or nil
    local max_slots = type(opts) == "table" and positive_int(opts.max_slots) or nil
    local raw = is_ready and type(wm.workspaces) == "table" and wm.workspaces or {}
    local active_num = is_ready and finite(wm.active_workspace) or nil
    local active_id = active_num ~= nil and math.floor(active_num) or nil

    if min_slots ~= nil then
        if max_slots ~= nil and min_slots > max_slots then
            min_slots = max_slots
        end
        local by_id = {}
        local highest = min_slots
        for _, workspace in raw do
            if type(workspace) == "table" then
                local id = positive_int(workspace.id)
                if id ~= nil and (max_slots == nil or id <= max_slots) then
                    by_id[id] = workspace
                    if id > highest then
                        highest = id
                    end
                end
            end
        end
        local items = {}
        for id = 1, highest do
            items[#items + 1] = normalize_workspace(by_id[id], id, id, active_id, is_ready)
        end
        return items
    end

    local items = {}
    if not is_ready then
        return items
    end
    for _, workspace in raw do
        if max_slots ~= nil and #items >= max_slots then
            break
        end
        if type(workspace) == "table" then
            local id_num = finite(workspace.id)
            if id_num ~= nil then
                local slot = #items + 1
                items[slot] = normalize_workspace(workspace, math.floor(id_num), slot, active_id, true)
            end
        end
    end
    return items
end

-- Focused window summary.
--   opts.max_chars  optional UTF-8 character limit for `text` (adds "…")
--   opts.fallback   optional string returned as `text` when `title` is empty
-- Returns:
--   available  whether the window manager service is available
--   focused    whether a window currently has focus
--   title      raw window title; "" when none
--   text       truncated `title`, or `opts.fallback` (default "") when empty
--   app_id     focused window app_id; "" when absent
--   class      focused window class; "" when absent
--   app        `app_id` when non-empty, else `class`; "" when absent
function model.window(opts)
    local fallback = type(opts) == "table" and type(opts.fallback) == "string" and opts.fallback or ""
    local max_chars = type(opts) == "table" and opts.max_chars or nil
    if not ready() then
        return {
            available = false,
            focused = false,
            title = "",
            text = fallback,
            app_id = "",
            class = "",
            app = "",
        }
    end
    local active = wm.active_window
    if type(active) ~= "table" then
        return {
            available = true,
            focused = false,
            title = "",
            text = fallback,
            app_id = "",
            class = "",
            app = "",
        }
    end
    local title = type(active.title) == "string" and active.title or ""
    local app_id = type(active.app_id) == "string" and active.app_id or ""
    local class = type(active.class) == "string" and active.class or ""
    local text = title ~= "" and truncate_utf8(title, max_chars) or fallback
    return {
        available = true,
        focused = true,
        title = title,
        text = text,
        app_id = app_id,
        class = class,
        app = app_id ~= "" and app_id or class,
    }
end

-- Focus workspace `id`; does nothing while unavailable or when `id` is not a
-- finite number, and returns whether the command reached the service.
function model.focus(id)
    local target = finite(id)
    if target == nil or not ready() then
        return false
    end
    wm.focus_workspace(math.floor(target))
    return true
end

-- Enable or disable compositor glass; does nothing while unavailable or when
-- the service lacks the method, and returns whether the command reached it.
function model.set_glass_enabled(enabled)
    if not ready() or wm.set_glass_enabled == nil then
        return false
    end
    wm.set_glass_enabled(enabled == true)
    return true
end

-- Set compositor glass blur and liquid strength; does nothing while
-- unavailable, when either argument is not a finite number, or when the
-- service lacks the method, and returns whether the command reached it.
function model.set_glass_strength(blur, liquid)
    local blur_num = finite(blur)
    local liquid_num = finite(liquid)
    if blur_num == nil or liquid_num == nil or not ready() or wm.set_glass_strength == nil then
        return false
    end
    wm.set_glass_strength(blur_num, liquid_num)
    return true
end

return model

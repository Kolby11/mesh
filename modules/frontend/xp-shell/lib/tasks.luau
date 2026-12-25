-- The taskbar's buttons: one per open window when the compositor lists them,
-- otherwise one per running application.
local tasks = {}

local function icon_fields(icon)
    icon = icon or ""
    return icon, string.sub(icon, 1, 1) == "/"
end

-- `mesh.apps` publishes no window class. Desktop IDs match it whole or by
-- their last segment (`org.gnome.Nautilus`), otherwise the name may.
local function app_for(apps, class)
    local wanted = string.lower(class or "")
    if wanted == "" or not apps.available then return nil end
    local named = nil
    for _, source in { apps.apps, apps.installed } do
        for _, app in source do
            local id = string.lower(app.id)
            if id == wanted or string.match(id, "[^.]+$") == wanted then return app end
            if string.lower(app.name) == wanted then named = named or app end
        end
    end
    return named
end

function tasks.has_windows(wm)
    return wm.available == true and wm.windows ~= nil and wm:supports("window-list")
end

function tasks.can_minimize(wm)
    return tasks.has_windows(wm) and wm:supports("window-actions")
end

-- `order` is the caller's table of the place each window ID first took.
-- The service lists windows by recent focus; a button must not move when its
-- window is focused.
function tasks.list(wm, apps, order)
    local list = {}
    if tasks.has_windows(wm) then
        local open = {}
        local last = 0
        for _, window in wm.windows do open[window.id] = true end
        for id, place in order do
            if open[id] then last = math.max(last, place) else order[id] = nil end
        end
        for index = #wm.windows, 1, -1 do
            local id = wm.windows[index].id
            if not order[id] then
                last += 1
                order[id] = last
            end
        end
        for _, window in wm.windows do
            local app = app_for(apps, window.app)
            local icon, has_file = icon_fields(app and app.icon)
            local name = window.title ~= "" and window.title or (app and app.name) or window.app
            list[#list + 1] = {
                id = window.id,
                is_window = true,
                name = name,
                icon = icon,
                has_file = has_file,
                focused = window.focused and window.minimized ~= true,
                minimized = window.minimized == true,
            }
        end
        table.sort(list, function(a, b) return order[a.id] < order[b.id] end)
    elseif apps.available then
        for _, app in apps.apps do
            if app.running then
                local icon, has_file = icon_fields(app.icon)
                list[#list + 1] = {
                    id = app.id,
                    is_window = false,
                    name = app.name,
                    icon = icon,
                    has_file = has_file,
                    focused = app.focused == true,
                    minimized = false,
                }
            end
        end
    end
    return list
end

return tasks

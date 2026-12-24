-- Presentation shared by the island's faces and panels: which semantic icon
-- a panel or a network shows.
local icons = {}

local PANEL = {
    home = "view-dashboard",
    workspaces = "view-grid",
    media = "audio-x-generic",
    notifications = "notifications",
    controls = "configure",
    calendar = "x-office-calendar",
    clock = "clock",
    weather = "weather-few-clouds",
    resources = "utilities-system-monitor",
    wallpaper = "preferences-desktop-wallpaper",
    capture = "media-record",
    notes = "document-edit",
    clipboard = "view-list",
    shortcuts = "input-keyboard",
    search = "system-search",
    launcher = "applications-all",
    system = "system-shutdown",
}

function icons.panel(id)
    return PANEL[id] or "view-dashboard"
end

-- The island's signal ladder has four steps, one more than the network
-- model's.
function icons.signal(strength)
    if strength >= 75 then
        return "network-wireless-signal-excellent"
    elseif strength >= 50 then
        return "network-wireless-signal-good"
    elseif strength >= 25 then
        return "network-wireless-signal-ok"
    end
    return "network-wireless-signal-weak"
end

-- `link` is the network model's `status()`.
function icons.network(link)
    if link.state == "wifi" then
        return icons.signal(link.strength)
    end
    return link.icon
end

function icons.network_label(link, t)
    if not link.connected then
        return t("network.offline")
    elseif link.kind == "ethernet" then
        return t("network.wired")
    end
    return link.ssid ~= "" and link.ssid or t("network.wifi")
end

-- "3:07" or "1:02:45" for a number of seconds.
function icons.duration(seconds)
    local total = math.max(0, math.floor(tonumber(seconds) or 0))
    local hours = total // 3600
    local minutes = (total % 3600) // 60
    local secs = total % 60
    if hours > 0 then
        return string.format("%d:%02d:%02d", hours, minutes, secs)
    end
    return string.format("%d:%02d", minutes, secs)
end

-- How long before `now` something happened: minutes within the hour, the time
-- of day today, the date before that.
function icons.when(time, t, now)
    time = math.floor(tonumber(time) or 0)
    local age = now - time
    if age < 60 then
        return t("notifications.now")
    elseif age < 3600 then
        return t("notifications.minutes", { count = age // 60 })
    elseif os.date("%Y-%j", time) == os.date("%Y-%j", now) then
        return mesh.locale.format_time(time)
    end
    return mesh.locale.format_date(time, "month_day")
end

return icons

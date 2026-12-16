-- Presentation shared by the island's faces and panels: which semantic icon
-- a panel, a weather condition, a network or a battery level shows.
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
    search = "system-search",
    launcher = "applications-all",
    system = "system-shutdown",
}

function icons.panel(id)
    return PANEL[id] or "view-dashboard"
end

-- Open-Meteo style condition words, matched loosely so other providers'
-- wording still finds an icon.
function icons.weather(condition, is_day)
    local text = string.lower(tostring(condition or ""))
    if string.find(text, "thunder", 1, true) or string.find(text, "storm", 1, true) then
        return "weather-storm"
    elseif string.find(text, "snow", 1, true) then
        return "weather-snow"
    elseif string.find(text, "shower", 1, true) then
        return "weather-showers-scattered"
    elseif string.find(text, "rain", 1, true) or string.find(text, "drizzle", 1, true) then
        return "weather-showers"
    elseif string.find(text, "fog", 1, true) or string.find(text, "mist", 1, true) then
        return "weather-fog"
    elseif string.find(text, "overcast", 1, true) then
        return "weather-overcast"
    elseif string.find(text, "cloud", 1, true) then
        return "weather-few-clouds"
    end
    return is_day == false and "weather-clear-night" or "weather-clear"
end

function icons.network(network)
    if not network or not network.available or network.kind == "none" or network.kind == "" then
        return "network-wireless-offline"
    elseif network.kind == "ethernet" then
        return "network-wired"
    end
    local signal = tonumber(network.signal) or 0
    if signal >= 75 then
        return "network-wireless-signal-excellent"
    elseif signal >= 50 then
        return "network-wireless-signal-good"
    elseif signal >= 25 then
        return "network-wireless-signal-ok"
    end
    return "network-wireless-signal-weak"
end

function icons.network_label(network, t)
    if not network or not network.available or network.kind == "none" or network.kind == "" then
        return t("network.offline")
    elseif network.kind == "ethernet" then
        return t("network.wired")
    end
    return network.ssid ~= "" and network.ssid or t("network.wifi")
end

function icons.battery(level, charging)
    if charging then
        return "battery-full-charging"
    end
    local value = tonumber(level) or 0
    if value >= 90 then
        return "battery-full"
    elseif value >= 40 then
        return "battery-good"
    elseif value >= 15 then
        return "battery-low"
    end
    return "battery-caution"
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

return icons

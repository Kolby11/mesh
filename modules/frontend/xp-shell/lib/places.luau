-- Finds the installed application behind an XP place such as My Computer.
-- `mesh.apps` publishes no categories, so each place lists the desktop IDs of
-- common applications by their last segment, in order of preference.
local places = {}

places.FILES = { "nautilus", "dolphin", "thunar", "nemo", "pcmanfm-qt", "pcmanfm", "cosmic-files", "caja", "index", "spacefm" }
places.TERMINAL = {
    "kitty", "alacritty", "foot", "ghostty", "wezterm", "konsole", "ptyxis", "console", "gnome-terminal", "terminal", "xterm",
}

local function segment(id)
    return string.match(string.lower(id), "[^.]+$") or ""
end

function places.find(apps, names)
    local source = #apps.installed > 0 and apps.installed or apps.apps
    local by_name = {}
    for _, app in source do
        local key = segment(app.id)
        by_name[key] = by_name[key] or app
    end
    for _, name in names do
        if by_name[name] then return by_name[name] end
    end
    return nil
end

return places

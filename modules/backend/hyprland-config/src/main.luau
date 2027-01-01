-- Hyprland configuration managed by MESH.
--
-- While `enabled` is on, this provider writes a Lua include for Hyprland's
-- config: binds that reach MESH surfaces through `mesh-shell`, and
-- appearance derived from the active theme's tokens. Hyprland loads the file
-- only through a line in its own config, which `install_include` adds on
-- request; with `live_apply` the same content also goes through
-- `hyprctl eval`, so changes show without a reload. The user's own files are
-- never rewritten.
--
-- The `glass` part owns the hyprglass plugin: it loads the plugin, defines the
-- `mesh*` presets and binds MESH's glass layers to them. The binding lives in
-- Hyprland's Lua state as `MESH_GLASS` and `MESH_GLASS_APPLY()`, so
-- `@mesh/hyprland-wm` can change strength and layer glass through the same
-- definition. `themes` holds per-theme overrides of any other setting.
--
-- The `titlebars` part owns the mesh-titlebars plugin the same way: it loads
-- the plugin and hands it a style through `MESH_TITLEBARS_APPLY()`, taken from
-- the theme's `--window-titlebar-*` tokens and skin.
--
-- The window look and the window rules come from three layers: the theme's
-- `--window-*` tokens (04 §2.1), then what the shell's composition seeds in
-- `shell_window` and `shell_rules`, then the user's `window` and
-- `window_rules`. A later layer replaces single values of an earlier one.
--
-- What MESH sets it can take back: the definitions below keep the value each
-- option had before MESH set it, the handles of the rules MESH added and the
-- animations it replaced, in Hyprland's Lua state. A value a new look no longer
-- sets, and all of them when the integration goes off, return to those.

state = {
    available = false,
    compositor = "hyprland",
    enabled = false,
    parts = {},
    binds = {},
    config_path = "",
    include_installed = false,
    applied = false,
    error = "",
    theme = "",
    theme_settings = {},
    glass_plugin = "",
    glass_loaded = false,
    titlebars_plugin = "",
    titlebars_loaded = false,
    titlebars_choice = "theme",
    missing_plugins = {},
    window = {},
    rules = {},
    rule_errors = {},
}

local APPLY_MS = 50

local DETECT = [==[printf '%s' "$HYPRLAND_INSTANCE_SIGNATURE"]==]
-- Atomically replaces the generated file and prints its path.
local WRITE = [==[d="${XDG_CONFIG_HOME:-$HOME/.config}/hypr/mesh"
mkdir -p "$d" && printf '%s' "$1" > "$d/generated.lua.tmp" && mv -f "$d/generated.lua.tmp" "$d/generated.lua" && printf '%s' "$d/generated.lua"]==]
-- Prints the generated file's path; succeeds when hyprland.lua loads it.
local CHECK_INCLUDE = [==[c="${XDG_CONFIG_HOME:-$HOME/.config}/hypr"
printf '%s' "$c/mesh/generated.lua"
grep -qsF 'hypr/mesh/generated.lua' "$c/hyprland.lua"]==]
-- Appends one guarded loader line to hyprland.lua, once. Exit 3: no Lua config.
local INSTALL_INCLUDE = [==[f="${XDG_CONFIG_HOME:-$HOME/.config}/hypr/hyprland.lua"
[ -f "$f" ] || exit 3
grep -qsF 'hypr/mesh/generated.lua' "$f" && exit 0
cat >> "$f" <<'EOF'

-- Added by MESH: load the compositor settings MESH generates. Delete these lines to opt out.
do local path = (os.getenv("XDG_CONFIG_HOME") or (os.getenv("HOME") .. "/.config")) .. "/hypr/mesh/generated.lua"; local file = io.open(path, "r"); if file then file:close(); dofile(path) end end
EOF]==]
-- Prints the first hyprglass plugin library found; exit 1 when none is.
local FIND_PLUGIN = [==[for f in "$HYPRGLASS_PLUGIN" /run/current-system/sw/lib/hyprglass.so "/etc/profiles/per-user/$USER/lib/hyprglass.so" "$HOME/.nix-profile/lib/hyprglass.so" /usr/lib/hyprland/plugins/hyprglass.so /usr/local/lib/hyprland/plugins/hyprglass.so; do
[ -n "$f" ] && [ -f "$f" ] && { printf '%s' "$f"; exit 0; }
done
exit 1]==]

-- The same for the mesh-titlebars plugin; `tools/hyprland-titlebars/install`
-- puts it in the first of these.
local FIND_TITLEBARS = [==[for f in "${XDG_DATA_HOME:-$HOME/.local/share}/mesh/hyprland/lib/mesh-titlebars.so" /run/current-system/sw/lib/mesh-titlebars.so "/etc/profiles/per-user/$USER/lib/mesh-titlebars.so" "$HOME/.nix-profile/lib/mesh-titlebars.so" /usr/lib/hyprland/plugins/mesh-titlebars.so /usr/local/lib/hyprland/plugins/mesh-titlebars.so; do
[ -f "$f" ] && { printf '%s' "$f"; exit 0; }
done
exit 1]==]

-- Shell actions a compositor bind can reach. `command` is the mesh-shell
-- argument list; surface names are the aliases modules declare in
-- `mesh.surface.aliases`, so a bind follows the active profile. `call` names a
-- Lua function of the generated config instead, which works on any desktop.
ACTIONS = {
    { id = "launcher", label = "Toggle launcher", command = "surface toggle launcher", keys = "SUPER + D" },
    { id = "control_center", label = "Toggle control center", command = "surface toggle control-center", keys = "SUPER + A" },
    { id = "notifications", label = "Toggle notifications", command = "surface toggle notifications", keys = "SUPER + SHIFT + N" },
    { id = "cheatsheet", label = "Toggle cheatsheet", command = "surface toggle cheatsheet", keys = "SUPER + Slash" },
    { id = "keybinds", label = "Toggle keybind help", command = "keys help", keys = "SUPER + F1" },
    { id = "settings", label = "Toggle settings", command = "surface toggle settings", keys = "SUPER + I" },
    { id = "session", label = "Toggle session menu", command = "surface toggle session", keys = "SUPER + Escape" },
    { id = "wallpapers", label = "Toggle wallpaper picker", command = "surface toggle wallpapers", keys = "CTRL + SUPER + T" },
    { id = "bar", label = "Toggle bar", command = "surface toggle bar", keys = "SUPER + J" },
    { id = "profile_next", label = "Switch to the next profile", command = "profile next", keys = "CTRL + SUPER + P" },
    { id = "restore_window", label = "Bring back the last minimized window", call = "MESH_RESTORE_WINDOW", keys = "CTRL + SUPER + M" },
    { id = "window_switcher", label = "Toggle window switcher", command = "surface toggle switcher", keys = "" },
    { id = "inspector", label = "Toggle inspector", command = "surface toggle inspector", keys = "" },
}

-- Runs inside Hyprland. Not every desktop shows minimized windows, so this one
-- needs no surface: each call returns the most recently used window from the
-- special workspace that `@mesh/hyprland-wm` and the title bars minimize to.
local RESTORE_WINDOW = [==[function MESH_RESTORE_WINDOW()
    local newest
    for _, window in ipairs(hl.get_windows()) do
        if window.workspace and window.workspace.name == "special:minimized"
            and (not newest or window.focus_history_id < newest.focus_history_id) then
            newest = window
        end
    end
    local workspace = hl.get_active_workspace()
    if not newest or not workspace then return end
    local target = "address:" .. newest.address
    hl.dispatch(hl.dsp.window.move({ workspace = workspace.id > 0 and tostring(workspace.id) or "name:" .. workspace.name, follow = false, window = target }))
    hl.dispatch(hl.dsp.focus({ window = target }))
end]==]

local PART_DEFAULTS = { keybinds = true, colors = true, decoration = true, animations = true, rules = true, glass = false }

-- Settings a theme override may not change: the master switch stays global.
local THEME_EXEMPT = { enabled = true, themes = true }

-- Layers hyprglass draws for, with their base preset and lens edge at the
-- default 22 px. Contour masking gives every shape MESH paints its own lens;
-- the threshold sits above the theme's shadow alpha and below its glass fill.
-- The dashboard and wallpaper picker raise it past their full-screen dimmers.
local GLASS_LAYERS = {
    ["@glass/widgets#default"] = { preset = "mesh", edge = 22 },
    ["@glass/bar#default"] = { preset = "mesh-pill", edge = 12 },
    ["@glass/dock#default"] = { preset = "mesh-pill", edge = 12 },
    ["@glass/notifications#default"] = { preset = "mesh", edge = 22 },
    ["@glass/dashboard#default"] = {
        preset = "mesh-dashboard", edge = 16, threshold = 0.40,
        min_blur = 1.0, extra_blur_passes = 2,
    },
    ["@mesh/settings#default"] = { preset = "mesh", edge = 22 },
    ["@glass/wallpapers#default"] = { preset = "mesh", edge = 22, threshold = 0.40 },
}

-- Runs inside Hyprland. `MESH_GLASS_STRENGTH` ({ blur, liquid }, 0-100) and
-- `MESH_GLASS_LAYERS` (false turns layer glass off) are written by
-- `@mesh/hyprland-wm`; both survive this definition being replaced.
local GLASS_APPLY = [==[function MESH_GLASS_APPLY()
    local hg = hl.plugin and hl.plugin.hyprglass
    local glass = MESH_GLASS
    if not hg or type(glass) ~= "table" then return end
    if not glass.on then
        hg.config({ layers = { enabled = false } })
        return
    end
    for _, preset in ipairs(glass.presets) do
        hg.preset(preset.name, preset.values)
    end
    hg.config({ enabled = false, layers = { enabled = MESH_GLASS_LAYERS ~= false } })
    local strength = MESH_GLASS_STRENGTH
    for namespace, layer in pairs(glass.layers) do
        local preset = layer.preset
        if type(strength) == "table" then
            preset = layer.preset .. "-live"
            local min_blur = strength.blur > 0 and layer.min_blur or glass.blur
            local passes = 1 + math.floor(strength.blur / 40) + (strength.blur > 0 and (layer.extra_blur_passes or 0) or 0)
            hg.preset(preset, {
                inherits = layer.preset,
                blur_strength = min_blur + (2 - min_blur) * strength.blur / 100,
                blur_iterations = math.min(4, passes),
                refraction_strength = 1.5 * glass.refraction * strength.liquid / 100,
                edge_thickness_px = math.floor(layer.edge * strength.liquid / 100 + 0.5),
            })
        end
        hg.layer(namespace, { preset = preset, mask_mode = "contour", mask_threshold = layer.threshold })
    end
end
MESH_GLASS_APPLY()]==]

-- Runs inside Hyprland. The plugin keeps its style across a config reload that
-- no longer sets one, so turning title bars off configures them off.
local TITLEBARS_APPLY = [==[function MESH_TITLEBARS_APPLY()
    local plugin = hl.plugin and hl.plugin.mesh_titlebars
    if plugin and type(MESH_TITLEBARS) == "table" then plugin.configure(MESH_TITLEBARS) end
end
MESH_TITLEBARS_APPLY()]==]

local TITLEBARS_OFF = "MESH_TITLEBARS = { enabled = false }\nif MESH_TITLEBARS_APPLY then MESH_TITLEBARS_APPLY() end"

-- Window menu labels by language; the provider has no catalog of its own.
local TITLEBAR_LABELS = {
    en = { restore = "Restore", minimize = "Minimize", maximize = "Maximize", float = "Float", top = "Always on Top", close = "Close" },
    sk = { restore = "Obnoviť", minimize = "Minimalizovať", maximize = "Maximalizovať", float = "Plávajúce okno", top = "Vždy navrchu", close = "Zavrieť" },
}

-- Runs inside Hyprland. `MESH_LOOK` maps option paths to values. An option's
-- value from before MESH first set it waits in `MESH_LOOK_BASE` and returns
-- once `MESH_LOOK` no longer names it. A config reload clears both.
local LOOK_APPLY = [==[function MESH_LOOK_APPLY()
    MESH_LOOK_BASE = MESH_LOOK_BASE or {}
    local values, changed = {}, false
    for path, saved in pairs(MESH_LOOK_BASE) do
        if MESH_LOOK[path] == nil then
            if saved.value ~= nil then values[path] = saved.value changed = true end
            MESH_LOOK_BASE[path] = nil
        end
    end
    for path, value in pairs(MESH_LOOK) do
        if MESH_LOOK_BASE[path] == nil then
            MESH_LOOK_BASE[path] = { value = hl.get_config and hl.get_config(path) }
        end
        values[path] = value
        changed = true
    end
    if changed then hl.config(values) end
end
MESH_LOOK_APPLY()]==]

-- Runs inside Hyprland, which adds rules and never replaces them: the previous
-- set is disabled by its handles before the new one is added.
local RULES_APPLY = [==[function MESH_RULES_APPLY()
    if MESH_RULES_ACTIVE == MESH_RULES.id then return end
    for _, rule in ipairs(MESH_RULE_HANDLES or {}) do
        if rule then rule:set_enabled(false) end
    end
    MESH_RULE_HANDLES = {}
    for _, rule in ipairs(MESH_RULES.windows) do
        MESH_RULE_HANDLES[#MESH_RULE_HANDLES + 1] = hl.window_rule(rule) or false
    end
    for _, rule in ipairs(MESH_RULES.layers) do
        MESH_RULE_HANDLES[#MESH_RULE_HANDLES + 1] = hl.layer_rule(rule) or false
    end
    MESH_RULES_ACTIVE = MESH_RULES.id
end
MESH_RULES_APPLY()]==]

-- Hyprland's Lua cannot read an animation, so the provider hands over what
-- `hyprctl animations` reported. `false` marks a session whose include
-- replaced them before anyone could read them; those return on a reload.
local ANIMATIONS_RESTORE = [==[if MESH_ANIMATION_BASE then
    for _, leaf in ipairs(MESH_ANIMATION_BASE) do pcall(hl.animation, leaf) end
end
MESH_ANIMATION_BASE = nil]==]

local ANIMATION_LEAVES = { "windowsIn", "windowsOut", "windowsMove", "fade", "fadeIn", "fadeOut", "border", "workspaces" }

-- One-time notice for a desktop whose compositor plugin is missing. The
-- provider has no catalog of its own.
local MISSING_PLUGIN = {
    ["mesh-titlebars"] = {
        en = { "Window title bars need a plugin", "This desktop draws title bars with the mesh-titlebars plugin for Hyprland, which is missing or was built for another version. In the MESH source folder run ./tools/hyprland-titlebars/install, or turn title bars off in Settings → Appearance → Windows." },
        sk = { "Titulkové pruhy okien potrebujú plugin", "Táto plocha kreslí titulkové pruhy pluginom mesh-titlebars pre Hyprland, ktorý chýba alebo bol zostavený pre inú verziu. V priečinku so zdrojovým kódom MESH spustite ./tools/hyprland-titlebars/install, alebo titulkové pruhy vypnite v časti Nastavenia → Vzhľad → Okná." },
    },
    hyprglass = {
        en = { "Liquid glass needs a plugin", "This desktop refracts what lies behind its panels with the hyprglass plugin for Hyprland, which is missing or could not be loaded. Install it from https://github.com/hyprnux/hyprglass for your Hyprland version, or turn Liquid glass off in Settings → Keyboard → Compositor." },
        sk = { "Tekuté sklo potrebuje plugin", "Táto plocha láme svetlo za panelmi pluginom hyprglass pre Hyprland, ktorý chýba alebo sa nedal načítať. Nainštalujte ho z https://github.com/hyprnux/hyprglass pre svoju verziu Hyprlandu, alebo tekuté sklo vypnite v časti Nastavenia → Klávesnica → Kompozitor." },
    },
}
local NOTICE_RETRY_MS = 5000
local NOTICE_ATTEMPTS = 6

local GLASS_OFF = "MESH_GLASS = { on = false }\nif MESH_GLASS_APPLY then MESH_GLASS_APPLY() end"

-- Runs inside Hyprland after the user's own config, which may bind hyprglass to
-- MESH's layers. Its mask is tuned for the glass theme's faint shadows: under
-- any other theme the shadow around a card would refract too. The plugin ignores
-- a second `hg.layer` for a namespace, so only the layer switch can undo that.
local GLASS_UNUSED = [==[MESH_GLASS = { on = false }
if hl.plugin and hl.plugin.hyprglass then
    hl.plugin.hyprglass.config({ layers = { enabled = false } })
end]==]

local function log_warn(message)
    mesh.log.warn("[hyprland-config] " .. message)
end

local function settings()
    local ok, value = pcall(mesh.config)
    return ok and type(value) == "table" and value or {}
end

local function flag(config, name, default)
    local value = config[name]
    if type(value) == "boolean" then return value end
    return default
end

local function number(value)
    if type(value) == "number" then return value end
    if type(value) == "string" then return tonumber((value:gsub("px$", ""))) end
    return nil
end

local function clamp(value, lo, hi)
    return math.max(lo, math.min(hi, value))
end

-- Key chords: modifiers, key names, `mouse:272` and `+` separators only, so a
-- chord can never leave its Lua string or the bind.
local function valid_keys(keys)
    return type(keys) == "string" and keys:match("^[%w_ :%+%-%.]+$") ~= nil and keys:match("%w") ~= nil
end

-- mesh-shell arguments: ids, aliases and subcommands. Hyprland runs exec
-- binds through a shell, so nothing here may be a shell metacharacter.
local function valid_args(args)
    return type(args) == "string" and args:match("^[%w@/#:%._%- ]+$") ~= nil
end

local function valid_program(program)
    return type(program) == "string" and program:match("^[%w/%._%-]+$") ~= nil
end

local function valid_plugin_path(path)
    return type(path) == "string" and path:match("^/[%w/%._%-%+]+%.so$") ~= nil
end

local function token(tokens, ...)
    if type(tokens) ~= "table" then return nil end
    for _, name in { ... } do
        local value = tokens[name]
        if value ~= nil then return value end
    end
    return nil
end

-- `--window-*` contract defaults (04 §2.1), for a token map that lacks them.
local WINDOW_DEFAULTS = {
    ["window.radius"] = "var(--radius-lg)",
    ["window.border.width"] = "var(--border-width-thin)",
    ["window.border.active"] = "color-mix(in srgb, var(--color-primary) 80%, transparent)",
    ["window.border.inactive"] = "color-mix(in srgb, var(--color-outline-variant) 50%, transparent)",
    ["window.gap.inner"] = "var(--spacing-xs)",
    ["window.gap.outer"] = "var(--spacing-sm)",
    ["window.shadow"] = "var(--shadow-umbra-lg)",
    ["window.blur"] = "var(--effect-backdrop-blur-surface-radius)",
    ["window.opacity.active"] = "1",
    ["window.opacity.inactive"] = "1",
    ["window.dim.inactive"] = "0",
    ["window.animation.open"] = "auto",
    ["window.animation.close"] = "auto",
    ["window.animation.workspace"] = "auto",
    ["window.animation.duration"] = "var(--animation-duration-medium)",
    ["window.animation.curve"] = "var(--animation-curves-bezier-standard)",
    ["window.rules"] = "none",
    ["window.frame.width"] = "0px",
    ["window.titlebar.display"] = "none",
    ["window.titlebar.height"] = "28px",
    ["window.titlebar.skin"] = "none",
    ["window.titlebar.background"] = "var(--color-surface-container-high)",
    ["window.titlebar.background.end"] = "var(--window-titlebar-background)",
    ["window.titlebar.background.inactive"] = "var(--color-surface-container)",
    ["window.titlebar.background.inactive.end"] = "var(--window-titlebar-background-inactive)",
    ["window.titlebar.line"] = "transparent",
    ["window.titlebar.align"] = "left",
    ["window.titlebar.icon"] = "show",
    ["window.titlebar.buttons"] = "right",
    ["window.titlebar.button.shape"] = "glyph",
    ["window.titlebar.button.close"] = "var(--color-error)",
    ["window.titlebar.button.minimize"] = "var(--color-secondary)",
    ["window.titlebar.button.maximize"] = "var(--color-primary)",
    ["window.titlebar.font"] = "var(--typography-family)",
    ["window.titlebar.text"] = "var(--color-on-surface)",
    ["window.titlebar.text.inactive"] = "var(--color-on-surface-variant)",
    ["window.titlebar.text.shadow"] = "transparent",
}

-- Theme values arrive raw, so `var(--x)` and `var(--x, fallback)` are
-- resolved here. A canonical token name is its CSS name with dots for dashes
-- (`radius.lg` is `--radius-lg`).
local function css_names(tokens)
    local names = {}
    if type(tokens) ~= "table" then return names end
    for name, value in tokens do
        if type(name) == "string" and name:sub(1, 1) ~= "@" then
            names["--" .. name:gsub("%.", "-")] = value
        end
    end
    return names
end

local function resolve(names, value)
    local function lookup(name)
        if names[name] ~= nil then return names[name] end
        return WINDOW_DEFAULTS[(name:sub(3):gsub("-", "."))]
    end
    if type(value) == "number" then return tostring(value) end
    if type(value) ~= "string" then return nil end
    for _ = 1, 8 do
        if not value:find("var(", 1, true) then return value end
        local missing = false
        value = value:gsub("var%(%s*(%-%-[%w%-]+)%s*,?%s*([^()]-)%)", function(name, fallback)
            local found = lookup(name)
            if found ~= nil then return tostring(found) end
            if fallback ~= "" then return fallback end
            missing = true
            return ""
        end)
        if missing then return nil end
    end
    return nil
end

local function hex2(value)
    return string.format("%02x", clamp(math.floor(value + 0.5), 0, 255))
end

-- CSS color -> { r, g, b, a } in 0..255, or nil for anything else. Besides
-- hex and rgb(a), `transparent` and the contract defaults' form
-- `color-mix(in srgb, <color> <p>%, transparent)` are understood.
function parse_color(value)
    if type(value) ~= "string" then return nil end
    value = value:match("^%s*(.-)%s*$"):lower()
    if value == "transparent" then return { 0, 0, 0, 0 } end
    local mixed, percent = value:match("^color%-mix%(%s*in%s+srgb%s*,%s*(.-)%s+([%d%.]+)%%%s*,%s*transparent%s*%)$")
    if mixed then
        local color = parse_color(mixed)
        if not color then return nil end
        color[4] = color[4] * clamp((tonumber(percent) or 100) / 100, 0, 1)
        return color
    end
    local hex = value:match("^#(%x+)$")
    if hex then
        if #hex == 3 or #hex == 4 then
            hex = hex:gsub("%x", "%0%0")
        end
        if #hex ~= 6 and #hex ~= 8 then return nil end
        local a = #hex == 8 and tonumber(hex:sub(7, 8), 16) or 255
        return { tonumber(hex:sub(1, 2), 16), tonumber(hex:sub(3, 4), 16), tonumber(hex:sub(5, 6), 16), a }
    end
    local body = value:match("^rgba?%((.-)%)$")
    if body then
        local parts = {}
        for part in body:gmatch("[^,%s/]+") do
            parts[#parts + 1] = part
        end
        if #parts < 3 then return nil end
        local r, g, b = tonumber(parts[1]), tonumber(parts[2]), tonumber(parts[3])
        if not (r and g and b) then return nil end
        local a = 255
        if parts[4] then
            local alpha = parts[4]
            local percent = alpha:match("^(.-)%%$")
            local fraction = percent and (tonumber(percent) or 100) / 100 or tonumber(alpha)
            if not fraction then return nil end
            a = clamp(fraction, 0, 1) * 255
        end
        return { r, g, b, a }
    end
    return nil
end

-- Hyprland color syntax, optionally replacing the alpha (0..1).
local function hypr_color(value, alpha)
    local color = parse_color(value)
    if not color then return nil end
    local a = alpha ~= nil and alpha * 255 or color[4]
    return "rgba(" .. hex2(color[1]) .. hex2(color[2]) .. hex2(color[3]) .. hex2(a) .. ")"
end

-- The first layer of a CSS box shadow, `0 10px 30px rgba(...)` -> offset,
-- blur, spread and color; nil for `none` or anything unparseable.
local function parse_shadow(value)
    if type(value) ~= "string" then return nil end
    local depth, cut = 0, nil
    for index = 1, #value do
        local char = value:sub(index, index)
        if char == "(" then depth += 1
        elseif char == ")" then depth -= 1
        elseif char == "," and depth == 0 then cut = index break end
    end
    if cut then value = value:sub(1, cut - 1) end
    local color = value:match("(rgba?%b())") or value:match("(#%x+)")
    local rest = color and value:gsub("rgba?%b()", ""):gsub("#%x+", "") or value
    local lengths = {}
    for length in rest:gmatch("%-?[%d%.]+") do
        lengths[#lengths + 1] = tonumber(length)
    end
    if #lengths < 2 then return nil end
    return { x = lengths[1], y = lengths[2], blur = lengths[3] or 0, spread = lengths[4] or 0, color = color }
end

-- `cubic-bezier(a, b, c, d)` -> { {a, b}, {c, d} }.
local function parse_bezier(value)
    if value == "linear" then return { { 0, 0 }, { 1, 1 } } end
    if type(value) ~= "string" then return nil end
    local body = value:match("cubic%-bezier%((.-)%)")
    if not body then return nil end
    local n = {}
    for part in body:gmatch("[^,%s]+") do
        n[#n + 1] = tonumber(part)
    end
    if #n ~= 4 then return nil end
    if n[1] < 0 or n[1] > 1 or n[3] < 0 or n[3] > 1 then return nil end
    return { { n[1], clamp(n[2], -2, 3) }, { n[3], clamp(n[4], -2, 3) } }
end

local function lua_value(value, indent)
    local kind = type(value)
    if kind == "string" then return string.format("%q", value) end
    if kind == "boolean" then return tostring(value) end
    if kind == "number" then
        if value == math.floor(value) and math.abs(value) < 1e9 then return string.format("%d", value) end
        return (string.format("%.3f", value):gsub("0+$", ""):gsub("%.$", ""))
    end
    indent = indent or ""
    local inner = indent .. "    "
    if next(value) == nil then return "{}" end
    if #value > 0 then
        local items = {}
        for _, item in value do
            items[#items + 1] = lua_value(item, inner)
        end
        return "{ " .. table.concat(items, ", ") .. " }"
    end
    local keys = {}
    for key in value do
        keys[#keys + 1] = key
    end
    table.sort(keys)
    local lines = {}
    for _, key in keys do
        local name = key:match("^[%a_][%w_]*$") and key or ("[" .. string.format("%q", key) .. "]")
        lines[#lines + 1] = inner .. name .. " = " .. lua_value(value[key], inner) .. ","
    end
    return "{\n" .. table.concat(lines, "\n") .. "\n" .. indent .. "}"
end

local function override(config, name, lo, hi)
    local value = number(config[name])
    return value and clamp(value, lo, hi) or nil
end

local function color_override(config, name)
    local value = config[name]
    if type(value) ~= "string" then return nil end
    return hypr_color(value)
end

local function effective_binds(config)
    local binds = {}
    local program = valid_program(config.command) and config.command or "mesh-shell"
    for _, action in ACTIONS do
        local keys = config["bind_" .. action.id]
        if keys == nil then keys = action.keys end
        if type(keys) ~= "string" then keys = "" end
        keys = keys:match("^%s*(.-)%s*$")
        binds[#binds + 1] = {
            action = action.id,
            label = action.label,
            keys = valid_keys(keys) and keys or "",
            command = action.command or "",
            call = action.call,
            program = program,
        }
    end
    if type(config.extra_binds) == "table" then
        local extra = {}
        for keys, args in config.extra_binds do
            if valid_keys(keys) and valid_args(args) then
                extra[#extra + 1] = { action = "extra", label = "Run mesh-shell " .. args, keys = keys, command = args, program = program }
            end
        end
        table.sort(extra, function(a, b) return a.keys < b.keys end)
        for _, bind in extra do
            binds[#binds + 1] = bind
        end
    end
    return binds
end

local function keybind_lines(binds, out, bound)
    out[#out + 1] = RESTORE_WINDOW
    out[#out + 1] = "--##! MESH"
    for _, bind in binds do
        if bind.keys ~= "" then
            local run = bind.call or "hl.dsp.exec_cmd(" .. lua_value(bind.program .. " " .. bind.command) .. ")"
            out[#out + 1] = "hl.unbind(" .. lua_value(bind.keys) .. ")"
            out[#out + 1] = "hl.bind(" .. lua_value(bind.keys) .. ", " .. run
                .. ", { description = " .. lua_value(bind.label) .. " })"
            bound[#bound + 1] = bind.keys
        end
    end
end

local function round(value)
    return value and math.floor(value + 0.5) or nil
end

local function length(value, hi)
    local parsed = number(value)
    return parsed and round(clamp(parsed, 0, hi)) or nil
end

local OPEN_STYLES = { none = true, fade = true, pop = true, slide = true, genie = true }
local WORKSPACE_STYLES = { none = true, fade = true, slide = true, ["slide-vertical"] = true, ["slide-fade"] = true }

local function choice(values)
    return function(value) return type(value) == "string" and values[value] and value or nil end
end

local function pixels(lo, hi)
    return function(value)
        local parsed = number(value)
        return parsed and round(clamp(parsed, lo, hi)) or nil
    end
end

local function ratio(lo, hi)
    return function(value)
        local parsed = number(value)
        return parsed and clamp(parsed, lo, hi) or nil
    end
end

local function milliseconds(value)
    local amount, unit = tostring(value):match("^%s*([%d%.]+)%s*(%a*)%s*$")
    amount = tonumber(amount)
    if not amount or (unit ~= "" and unit ~= "ms" and unit ~= "s") then return nil end
    return clamp(unit == "s" and amount * 1000 or amount, 0, 3000)
end

-- A switch is `true`/`false` in settings and one of two keywords in CSS.
local function switch(on, off)
    return function(value)
        if value == true or value == on then return true end
        if value == false or value == off then return false end
        return nil
    end
end

-- Every value of the look that is one token and one key of `shell_window` and
-- `window`: the key, the token and the parser that rejects anything else.
-- Windows below 40 % opacity would be easy to lose, so nothing can ask for less.
local LOOK = {
    { "rounding", "window.radius", pixels(0, 64) },
    { "border_size", "window.border.width", pixels(0, 16) },
    { "gaps_in", "window.gap.inner", pixels(0, 64) },
    { "gaps_out", "window.gap.outer", pixels(0, 128) },
    { "active_border", "window.border.active", hypr_color },
    { "inactive_border", "window.border.inactive", hypr_color },
    { "opacity", "window.opacity.active", ratio(0.4, 1) },
    { "opacity_inactive", "window.opacity.inactive", ratio(0.4, 1) },
    { "dim", "window.dim.inactive", ratio(0, 0.8) },
    { "animation_open", "window.animation.open", choice(OPEN_STYLES) },
    { "animation_close", "window.animation.close", choice(OPEN_STYLES) },
    { "animation_workspace", "window.animation.workspace", choice(WORKSPACE_STYLES) },
    { "animation_duration", "window.animation.duration", milliseconds },
    { "animation_curve", "window.animation.curve", parse_bezier },
    { "titlebar", "window.titlebar.display", switch("bar", "none") },
    { "titlebar_height", "window.titlebar.height", pixels(16, 96) },
    { "titlebar_background", "window.titlebar.background", hypr_color },
    { "titlebar_background_end", "window.titlebar.background.end", hypr_color },
    { "titlebar_background_inactive", "window.titlebar.background.inactive", hypr_color },
    { "titlebar_background_inactive_end", "window.titlebar.background.inactive.end", hypr_color },
    { "titlebar_line", "window.titlebar.line", hypr_color },
    { "titlebar_text", "window.titlebar.text", hypr_color },
    { "titlebar_text_inactive", "window.titlebar.text.inactive", hypr_color },
    { "titlebar_align", "window.titlebar.align", choice({ left = true, center = true }) },
    { "titlebar_icon", "window.titlebar.icon", switch("show", "none") },
    { "titlebar_buttons", "window.titlebar.buttons", choice({ left = true, right = true }) },
    { "titlebar_button_shape", "window.titlebar.button.shape", choice({ glyph = true, box = true, dot = true, text = true }) },
    { "titlebar_button_close", "window.titlebar.button.close", hypr_color },
    { "titlebar_button_minimize", "window.titlebar.button.minimize", hypr_color },
    { "titlebar_button_maximize", "window.titlebar.button.maximize", hypr_color },
}

-- What Settings shows, and the difference `follows_theme` reports.
local PUBLISHED = {
    "rounding", "border_size", "gaps_in", "gaps_out", "shadow", "blur", "opacity", "opacity_inactive", "dim",
    "animation_open", "animation_close", "animation_workspace", "titlebar", "titlebar_height",
    "titlebar_buttons", "titlebar_button_shape", "titlebar_align", "titlebar_icon",
}

--- The active theme's window look from its `--window-*` tokens, in Hyprland
--- units. Unparseable values are nil and leave Hyprland's own value.
function theme_window(tokens)
    local names = css_names(tokens)
    local function read(name)
        local value = token(tokens, name)
        if value == nil then value = WINDOW_DEFAULTS[name] end
        return resolve(names, value)
    end
    local look = {}
    for _, entry in LOOK do
        look[entry[1]] = entry[3](read(entry[2]))
    end
    -- At their neutral values the compositor keeps what the user configured.
    if look.opacity == 1 then look.opacity = nil end
    if look.opacity_inactive == 1 then look.opacity_inactive = nil end
    if look.dim == 0 then look.dim = nil end
    local shadow = parse_shadow(read("window.shadow"))
    local blur = number(read("window.blur"))
    look.shadow = shadow ~= nil
    look.shadow_shape = shadow
    look.shadow_color = (shadow and hypr_color(shadow.color)) or hypr_color(resolve(names, token(tokens, "color.shadow")), 0.35)
    look.blur = blur ~= nil and blur > 0
    look.blur_radius = blur or 0
    return look
end

-- Lays the values of one settings object over `look`; returns whether it held
-- any. A string may refer to theme roles with var(). Values that do not parse
-- are ignored.
local function lay_over(look, own, names)
    if type(own) ~= "table" then return false end
    local any = false
    local function put(key, value)
        if value == nil then return end
        look[key] = value
        any = true
    end
    for _, entry in LOOK do
        local value = own[entry[1]]
        if value ~= nil then put(entry[1], entry[3](type(value) == "string" and resolve(names, value) or value)) end
    end
    -- A skin's images carry their own colors and buttons.
    if own.titlebar_background ~= nil or own.titlebar_button_shape ~= nil then look.skinless = true end
    if type(own.shadow) == "boolean" then put("shadow", own.shadow) end
    put("shadow_color", color_override(own, "shadow_color"))
    put("shadow_range", override(own, "shadow_range", 0, 200))
    if type(own.blur) == "boolean" then put("blur", own.blur) end
    put("blur_size", override(own, "blur_size", 1, 40))
    put("blur_passes", override(own, "blur_passes", 1, 6))
    return any
end

--- The window look in effect: the theme's, under the shell's `shell_window`,
--- under the user's `window`. `follows_theme` is true when the user set none,
--- and `theme` holds the published values without the user's.
function effective_window(config, tokens)
    local names = css_names(tokens)
    local look = theme_window(tokens)
    lay_over(look, config.shell_window, names)
    local design = {}
    for _, key in PUBLISHED do design[key] = look[key] end
    look.theme = design
    look.follows_theme = not lay_over(look, config.window, names)
    look.blur_size = look.blur_size or clamp(math.floor(look.blur_radius / 3 + 0.5), 1, 40)
    look.blur_passes = look.blur_passes or (look.blur_radius > 16 and 3 or 2)
    return look
end

-- Hyprland grows a shadow by `range` on every side, then offsets it. A sharp
-- CSS drop shadow (`5px 5px 0`) shows only below and right of the box, so part
-- of the offset becomes range that stays hidden behind the window.
local function shadow_geometry(shape, range_override)
    shape = shape or { x = 0, y = 4, blur = 12, spread = 0 }
    if shape.blur > 0 then
        return range_override or round(shape.blur), { round(shape.x), round(shape.y) }, false
    end
    local inset = math.floor(math.min(math.abs(shape.x), math.abs(shape.y)) / 2)
    local function toward_zero(offset)
        if offset > 0 then return offset - inset end
        if offset < 0 then return offset + inset end
        return 0
    end
    return range_override or round(math.max(0, shape.spread) + inset),
        { round(toward_zero(shape.x)), round(toward_zero(shape.y)) }, true
end

-- A skin token names the skin's `title-active.png`; the plugin finds the other
-- images beside it. Core has already made the path absolute.
local function skin_directory(value)
    if type(value) ~= "string" then return nil end
    local path = value:match("^%s*url%(%s*[\"']?(.-)[\"']?%s*%)%s*$")
    local directory = path and path:match("^(/.+)/title%-active%.png$")
    if not directory or directory:find("[%c\"\\\\]") then return nil end
    return directory
end

--- The style mesh-titlebars draws with: the look's title bar values, the
--- theme's skin and font, and menu colors from its semantic roles. The frame
--- belongs to the skin, so a theme without one gets a bar inside Hyprland's own
--- border.
function titlebar_style(config, tokens, locale, look)
    look = look or effective_window(config, tokens)
    local names = css_names(tokens)
    local function read(name)
        local value = token(tokens, name)
        if value == nil then value = WINDOW_DEFAULTS[name] end
        return resolve(names, value)
    end
    local function color(name)
        return hypr_color(resolve(names, token(tokens, name)))
    end
    local skin = not look.skinless and skin_directory(read("window.titlebar.skin")) or nil
    local font = read("window.titlebar.font")
    local exclude = {}
    for _, name in type(config.titlebars_exclude) == "table" and config.titlebars_exclude or {} do
        if type(name) == "string" and name ~= "" and #name <= 128 then exclude[#exclude + 1] = name end
    end
    local language = type(locale) == "string" and locale:match("^%a+") or "en"
    return {
        enabled = true,
        height = look.titlebar_height or 28,
        frame = skin and length(read("window.frame.width"), 24) or 0,
        skin = skin,
        font = type(font) == "string" and font:gsub("[\"']", "") or nil,
        background = look.titlebar_background,
        background_end = look.titlebar_background_end,
        background_inactive = look.titlebar_background_inactive,
        background_inactive_end = look.titlebar_background_inactive_end,
        line = look.titlebar_line,
        text = look.titlebar_text,
        text_inactive = look.titlebar_text_inactive,
        text_shadow = hypr_color(read("window.titlebar.text.shadow")),
        align = look.titlebar_align,
        icon = look.titlebar_icon ~= false,
        buttons = look.titlebar_buttons,
        button_shape = look.titlebar_button_shape,
        button_close = look.titlebar_button_close,
        button_minimize = look.titlebar_button_minimize,
        button_maximize = look.titlebar_button_maximize,
        menu_background = color("color.surface-bright"),
        menu_text = color("color.on-surface"),
        menu_disabled = color("color.disabled"),
        menu_border = color("color.outline"),
        menu_selected = color("color.primary"),
        menu_selected_text = color("color.on-primary"),
        labels = TITLEBAR_LABELS[language] or TITLEBAR_LABELS.en,
        exclude = #exclude > 0 and exclude or nil,
    }
end

-- ---------------------------------------------------------------------------
-- Window rules: the typed vocabulary of `mesh.compositor` (guide, Window
-- rules). Themes and settings are untrusted here. A rule names a selector and
-- properties from the tables below, and only values their parsers return reach
-- the generated Lua.
-- ---------------------------------------------------------------------------

local RULE_LIMIT = 64
local RULE_TEXT_LIMIT = 8192
local RULE_ERROR_LIMIT = 16

local function boolean(value)
    if value == true or value == "on" then return true end
    if value == false or value == "off" then return false end
    return nil
end

local WINDOW_PROPERTIES = {
    opacity = ratio(0.4, 1),
    opacity_inactive = ratio(0.4, 1),
    blur = boolean,
    radius = pixels(0, 64),
    border = pixels(0, 16),
    shadow = boolean,
    dim = boolean,
    dim_around = boolean,
    titlebar = boolean,
    float = boolean,
    center = boolean,
    animation = choice(OPEN_STYLES),
    enabled = boolean,
}
local SURFACE_PROPERTIES = {
    blur = boolean,
    dim_around = boolean,
    animation = choice({ none = true, fade = true, pop = true, slide = true }),
    enabled = boolean,
}

local function any_of(names)
    return { class = "^(" .. table.concat(names, "|") .. ")$" }
end

-- What each kind matches, from the widest to the narrowest, which is also the
-- order the rules are written in: a later one wins.
local WINDOW_KINDS = {
    { "window", { { class = ".*" } } },
    { "floating", { { float = true } } },
    { "dialog", { { modal = true } } },
    { "terminal", { any_of({
        "kitty", "foot", "footclient", "Alacritty", "org[.]wezfurlong[.]wezterm", "com[.]mitchellh[.]ghostty",
        "org[.]gnome[.](Terminal|Console|Ptyxis)", "org[.]kde[.](konsole|yakuake)", "xfce4-terminal", "XTerm", "URxvt",
        "st-256color", "Terminator", "Tilix", "com[.]raggesilver[.]BlackBox", "io[.]elementary[.]terminal", "rio", "contour",
    }) } },
    { "picture-in-picture", { { title = "^[Pp]icture[ -]in[ -][Pp]icture$" }, { title = "^Obraz v obraze$" } } },
    { "file-picker", { any_of({ "xdg-desktop-portal(-[a-z]+)?", "org[.]freedesktop[.]impl[.]portal[.]desktop[.][a-z]+" }) } },
    { "auth-prompt", { any_of({
        "hyprpolkitagent", "org[.]hyprland[.]hyprpolkitagent", "polkit-gnome-authentication-agent-1", "polkit-mate-authentication-agent-1",
        "org[.]kde[.]polkit-kde-authentication-agent-1", "lxqt-policykit-agent", "xfce-polkit", "gcr-prompter", "pinentry(-[a-z0-9]+)*",
    }) } },
}
local KIND_ORDER = {}
for index, kind in ipairs(WINDOW_KINDS) do KIND_ORDER[kind[1]] = index end

-- RE2 reads every other character an application or module id may hold as itself.
local function literal(name)
    return (name:gsub("%.", "[.]"))
end

-- `terminal`, `class:org.gnome.Calculator`, `surfaces` or
-- `surface:@scope/name` -> matches, properties and rank; nil otherwise.
local function rule_selector(selector)
    if type(selector) ~= "string" or #selector > 160 then return nil end
    if KIND_ORDER[selector] then
        return { layer = false, rank = KIND_ORDER[selector], matches = WINDOW_KINDS[KIND_ORDER[selector]][2], properties = WINDOW_PROPERTIES }
    end
    if selector == "surfaces" then
        return { layer = true, rank = 0, matches = { { namespace = "^@[a-z0-9_-]+/.*$" } }, properties = SURFACE_PROPERTIES }
    end
    local class = selector:match("^class:([%w%._%-]+)$")
    if class then
        return { layer = false, rank = 100, matches = { { class = "^" .. literal(class) .. "$" } }, properties = WINDOW_PROPERTIES }
    end
    local surface = selector:match("^surface:(@[a-z0-9_%-]+/[a-z0-9_%.%-]+)$")
    if surface then
        return { layer = true, rank = 1, matches = { { namespace = "^" .. literal(surface) .. "([#:].*)?$" } }, properties = SURFACE_PROPERTIES }
    end
    return nil
end

-- A rejected name shown to the user: printable, short and on one line.
local function shown(text)
    return (tostring(text):gsub("[^%w%p ]", "?"):sub(1, 60))
end

--- The `--window-rules` value as a map of selector to properties:
--- `terminal opacity(0.92 0.86) blur(on), class(org.gnome.Clocks) float(on)`.
--- The second value lists what was not understood.
function parse_rules(text)
    local rules, errors = {}, {}
    if type(text) ~= "string" then return rules, errors end
    text = text:match("^%s*(.-)%s*$")
    if text == "" or text == "none" then return rules, errors end
    if #text > RULE_TEXT_LIMIT then return rules, { "rules longer than " .. RULE_TEXT_LIMIT .. " characters" } end
    for part in (text .. ","):gmatch("%s*(.-)%s*,") do
        local selector, rest = part:match("^([%a%-]+)(.*)$")
        if selector then
            local argument, after = rest:match("^%(%s*[\"']?([^%(%)\"']*)[\"']?%s*%)(.*)$")
            if argument then selector, rest = selector .. ":" .. argument:match("^(.-)%s*$"), after end
            local properties = rules[selector] or {}
            rules[selector] = properties
            local leftover = rest:gsub("([%a%-]+)%(%s*([%w%.%- ]-)%s*%)", function(name, value)
                name = name:gsub("%-", "_")
                local first, second = value:match("^(%S+)%s+(%S+)$")
                if name == "opacity" and first then
                    properties.opacity, properties.opacity_inactive = first, second
                else
                    properties[name] = value
                end
                return ""
            end)
            if leftover:match("%S") then errors[#errors + 1] = shown(selector .. ": " .. leftover:match("^%s*(.-)%s*$")) end
        elseif part ~= "" then
            errors[#errors + 1] = shown(part)
        end
    end
    return rules, errors
end

--- The rules in effect from the theme's token, `shell_rules` and
--- `window_rules`, as `{ selector, source, sources, enabled, properties }` in
--- the order they apply, and what was rejected. `source` is the first layer
--- that offers the rule. A later layer replaces single properties.
function effective_rules(config, tokens)
    local names = css_names(tokens)
    local value = token(tokens, "window.rules")
    local themed, errors = parse_rules(type(value) == "string" and (resolve(names, value) or value) or nil)
    local merged = {}
    local function reject(source, text)
        if #errors < RULE_ERROR_LIMIT then errors[#errors + 1] = source .. ": " .. shown(text) end
    end
    for _, layer in { { "theme", themed }, { "shell", config.shell_rules }, { "user", config.window_rules } } do
        local source, rules = layer[1], layer[2]
        local selectors = {}
        for selector in type(rules) == "table" and rules or {} do selectors[#selectors + 1] = tostring(selector) end
        table.sort(selectors)
        for index, selector in ipairs(selectors) do
            local target = rule_selector(selector)
            local properties = rules[selector]
            if index > RULE_LIMIT then
                reject(source, "more than " .. RULE_LIMIT .. " rules")
                break
            elseif not target or type(properties) ~= "table" then
                reject(source, selector)
            else
                local rule = merged[selector] or { selector = selector, source = source, properties = {}, target = target }
                for name, raw in properties do
                    local parse = target.properties[name]
                    local parsed = nil
                    if parse then parsed = parse(raw) end
                    if parsed == nil then
                        reject(source, selector .. " " .. tostring(name))
                    else
                        rule.properties[name] = parsed
                    end
                end
                if next(rule.properties) ~= nil then merged[selector] = rule end
            end
        end
    end
    local list = {}
    for _, rule in merged do
        rule.enabled = rule.properties.enabled ~= false
        rule.properties.enabled = nil
        -- What only switches a rule off, or on, is not a rule.
        if next(rule.properties) ~= nil then list[#list + 1] = rule end
    end
    table.sort(list, function(a, b)
        if a.target.layer ~= b.target.layer then return b.target.layer end
        if a.target.rank ~= b.target.rank then return a.target.rank < b.target.rank end
        return a.selector < b.selector
    end)
    return list, errors
end

local WINDOW_STYLES = { fade = "popin 100%", pop = "popin 85%", slide = "slide", genie = "gnomed" }
local SURFACE_STYLES = { fade = "fade", pop = "popin 90%", slide = "slide" }
local WORKSPACE_STYLE = { fade = "fade", slide = "slide", ["slide-vertical"] = "slidevert", ["slide-fade"] = "slidefade 15%" }

-- The tag mesh-titlebars reads. A tag needs no plugin, so a rule about title
-- bars stays valid while the plugin is not loaded.
local NO_TITLEBAR = "mesh-no-titlebar"

local function window_effects(p)
    local out = {}
    if p.opacity or p.opacity_inactive then
        local active = p.opacity or 1
        -- Fullscreen content stays opaque.
        out.opacity = string.format("%.2f override %.2f override 1.0 override", active, p.opacity_inactive or active)
    end
    if p.blur ~= nil then out.no_blur = not p.blur end
    out.rounding = p.radius
    out.border_size = p.border
    if p.shadow ~= nil then out.no_shadow = not p.shadow end
    if p.dim ~= nil then out.no_dim = not p.dim end
    out.dim_around = p.dim_around
    if p.titlebar ~= nil then out.tag = (p.titlebar and "-" or "+") .. NO_TITLEBAR end
    if p.float ~= nil then out[p.float and "float" or "tile"] = true end
    out.center = p.center
    if p.animation == "none" then
        out.no_anim = true
    elseif p.animation then
        out.animation = WINDOW_STYLES[p.animation]
    end
    return out
end

local function surface_effects(p)
    local out = { blur = p.blur, dim_around = p.dim_around }
    -- Shadows and other faint pixels stay clear.
    if p.blur then out.ignore_alpha = 0.3 end
    if p.animation == "none" then
        out.no_anim = true
    elseif p.animation then
        out.no_anim = false
        out.animation = SURFACE_STYLES[p.animation]
    end
    return out
end

local function checksum(text)
    local hash = 5381
    for index = 1, #text do hash = (hash * 33 + text:byte(index)) % 4294967296 end
    return string.format("%08x-%d", hash, #text)
end

-- The rules as Hyprland's rule tables.
local function rule_set(rules, glass)
    local set = {
        windows = {},
        -- MESH surfaces drive their own open, close and resize transitions in CSS.
        layers = { { match = { namespace = "^@[a-z0-9_-]+/.*$" }, no_anim = true } },
    }
    if not glass then
        -- Surfaces that opt into blur carry a `:blur` namespace suffix.
        set.layers[#set.layers + 1] = { match = { namespace = "^@[a-z0-9_-]+/.*:blur$" }, blur = true, ignore_alpha = 0 }
    end
    for _, rule in rules do
        if rule.enabled then
            local effects = (rule.target.layer and surface_effects or window_effects)(rule.properties)
            for _, match in rule.target.matches do
                local entry = { match = match }
                for name, value in effects do entry[name] = value end
                local list = rule.target.layer and set.layers or set.windows
                list[#list + 1] = entry
            end
        end
    end
    return set
end

local function appearance(tokens, parts, look)
    local values = {}
    if parts.colors then
        values["general.col.active_border"] = look.active_border
        values["general.col.inactive_border"] = look.inactive_border
        values["misc.background_color"] = hypr_color(token(tokens, "color.background", "color.surface"), 1)
        values["decoration.shadow.color"] = look.shadow_color
    end
    if parts.decoration then
        values["decoration.rounding"] = look.rounding
        values["general.border_size"] = look.border_size
        values["general.gaps_in"] = look.gaps_in
        values["general.gaps_out"] = look.gaps_out
        values["decoration.blur.enabled"] = look.blur
        if look.blur then
            values["decoration.blur.size"] = math.floor(look.blur_size)
            values["decoration.blur.passes"] = math.floor(look.blur_passes)
        end
        values["decoration.shadow.enabled"] = look.shadow
        if look.shadow then
            local range, offset, sharp = shadow_geometry(look.shadow_shape, look.shadow_range)
            values["decoration.shadow.range"] = range
            values["decoration.shadow.offset"] = offset
            values["decoration.shadow.sharp"] = sharp
        end
        values["decoration.active_opacity"] = look.opacity
        values["decoration.inactive_opacity"] = look.opacity_inactive
        if look.dim then
            values["decoration.dim_inactive"] = look.dim > 0
            if look.dim > 0 then values["decoration.dim_strength"] = look.dim end
        end
    end
    return values
end

-- Curves and animation leaves of the look; false when it leaves every
-- animation to the compositor.
local function animation_lines(config, look, out)
    local open, close, workspace = look.animation_open, look.animation_close, look.animation_workspace
    if not (open or close or workspace) then return false end
    out[#out + 1] = "if MESH_ANIMATION_BASE == nil then MESH_ANIMATION_BASE = false end"
    out[#out + 1] = "hl.curve(\"mesh_window\", { type = \"bezier\", points = "
        .. lua_value(look.animation_curve or { { 0.2, 0 }, { 0, 1 } }) .. " })"
    local speed = override(config, "animation_speed", 0.1, 10) or 1
    local duration = look.animation_duration or 300
    local leaves = {}
    local function leaf(name, style, scale, shape)
        -- Hyprland speeds are in deciseconds.
        local ds = duration * scale / 100 / speed
        if style == "none" or ds < 0.1 then
            leaves[#leaves + 1] = { leaf = name, enabled = false }
        else
            leaves[#leaves + 1] = { leaf = name, enabled = true, speed = clamp(ds, 0.1, 50), bezier = "mesh_window", style = shape }
        end
    end
    if open or close then
        leaf("windowsMove", open == "none" and close == "none" and "none" or "move", 1)
        leaf("fade", "fade", 0.7)
        leaf("border", "fade", 1)
    end
    if open then
        leaf("windowsIn", open, 1, WINDOW_STYLES[open])
        leaf("fadeIn", open, 0.7)
    end
    if close then
        leaf("windowsOut", close, 0.7, WINDOW_STYLES[close])
        leaf("fadeOut", close, 0.7)
    end
    if workspace then leaf("workspaces", workspace, 1.3, WORKSPACE_STYLE[workspace]) end
    for _, entry in leaves do
        out[#out + 1] = "hl.animation(" .. lua_value(entry):gsub("\n%s*", " ") .. ")"
    end
    return true
end

-- hyprglass presets modelled on NextKDE's "liquid" preset: near-zero blur,
-- refraction confined to an edge band, no colour fringing, body lens or plugin
-- highlights. The theme paints reflection, tint and hairlines on top.
local function glass_definition(config)
    local blur = override(config, "glass_blur", 0, 2) or 0.15
    local refraction = override(config, "glass_refraction", 0, 1) or 0.4
    local edge = override(config, "glass_edge", 4, 64) or 22
    local function scaled(px)
        return math.max(1, math.floor(px * edge / 22 + 0.5))
    end
    local layers = {}
    for namespace, layer in GLASS_LAYERS do
        layers[namespace] = {
            preset = layer.preset,
            edge = scaled(layer.edge),
            threshold = layer.threshold or 0.04,
            min_blur = layer.min_blur,
            extra_blur_passes = layer.extra_blur_passes,
        }
    end
    return {
        on = true,
        blur = blur,
        refraction = refraction,
        presets = {
            { name = "mesh", values = {
                inherits = "clear",
                blur_strength = blur,
                blur_iterations = 1,
                refraction_strength = refraction,
                refraction_spread = 0,
                chromatic_aberration = 0,
                edge_thickness_px = edge,
                edge_height = 0,
                fresnel_strength = 0,
                specular_strength = 0,
                bevel_strength = 0,
                lens_distortion = 0,
                tint_color = 0xffffff00,
                noise_strength = 0,
                brightness = 1,
                contrast = 1,
                saturation = 1,
                vibrancy = 0,
                adaptive_dim = 0,
                adaptive_boost = 0,
            } },
            { name = "mesh-pill", values = { inherits = "mesh", edge_thickness_px = scaled(12) } },
            { name = "mesh-dashboard", values = {
                inherits = "mesh", blur_strength = 1.0, blur_iterations = 3, edge_thickness_px = scaled(16),
            } },
        },
        layers = layers,
    }
end

local function glass_lines(config, out)
    out[#out + 1] = "MESH_GLASS = " .. lua_value(glass_definition(config))
    out[#out + 1] = GLASS_APPLY
end

-- Startup only: Hyprland loads the plugin while it reads its config. Live,
-- the provider loads it with `hyprctl plugin load` before applying. Every read
-- has to name the plugin, loaded or not: Hyprland unloads one that a config
-- reload stops naming, and reloads after each load, so a line skipped once the
-- plugin is there loads and unloads it until Hyprland crashes.
local function plugin_load_line(path)
    return "if hl.plugin and hl.plugin.load then pcall(hl.plugin.load, " .. lua_value(path) .. ") end"
end

--- The settings in effect: `config` with the active theme's entry in
--- `themes` laid over it. Returns the merged table and the theme id.
function effective_settings(config)
    config = type(config) == "table" and config or {}
    local shell = type(config.__shell) == "table" and config.__shell or {}
    local theme = type(shell.theme) == "string" and shell.theme or ""
    local themes = type(config.themes) == "table" and config.themes or {}
    local overrides = themes[theme]
    if type(overrides) ~= "table" then return config, theme end
    local merged = {}
    for key, value in config do merged[key] = value end
    for key, value in overrides do
        if not THEME_EXEMPT[key] then merged[key] = value end
    end
    -- A theme's window values and rules lie over the profile's one by one.
    for _, name in { "window", "window_rules" } do
        if type(config[name]) == "table" and type(overrides[name]) == "table" then
            local values = {}
            for key, value in config[name] do values[key] = value end
            for key, value in overrides[name] do values[key] = value end
            merged[name] = values
        end
    end
    return merged, theme
end

-- A theme id in the header comment may not end the comment.
local function comment(value, fallback)
    return type(value) == "string" and value:gsub("[^%w@/:._ %-]", "?"):sub(1, 120) or fallback
end

--- Builds the Hyprland Lua for `config` (the provider settings) and `tokens`
--- (the active theme's token map). Returns `{ file, live, binds, bound,
--- parts, window, rules, rule_errors, animated }`:
--- `file` is the include written to disk; `live` is what `hyprctl eval`
--- applies (the same minus the startup plugin load); `bound` lists the chords
--- the binds take; `window` is the window look in effect beside the theme's.
--- With the `glass` part on, `plugin` is the hyprglass library the include
--- loads, and with title bars on, `titlebars` is the mesh-titlebars library;
--- without one the windows keep Hyprland's border.
function generate_config(config, tokens, plugin, titlebars)
    config = effective_settings(config)
    local parts = {}
    for name, default in PART_DEFAULTS do
        parts[name] = flag(config, name, default)
    end
    local look = effective_window(config, tokens)
    if config.titlebars == "on" or config.titlebars == "off" then look.titlebar = config.titlebars == "on" end
    parts.titlebars = look.titlebar == true
    local binds = effective_binds(config)
    local shell = type(config.__shell) == "table" and config.__shell or {}
    local header = {
        "-- Generated by MESH (@mesh/hyprland-config). MESH rewrites this file;",
        "-- change these values in MESH settings instead.",
        "-- Theme: " .. comment(shell.theme, "unknown") .. " (" .. comment(shell.theme_color_scheme or shell.theme_mode, "default") .. ")",
    }
    local body, bound = {}, {}
    if parts.keybinds then
        keybind_lines(binds, body, bound)
    end
    local titlebar = parts.titlebars and titlebar_style(config, tokens, shell.locale, look) or nil
    local bars = titlebar ~= nil and valid_plugin_path(titlebars)
    if bars and titlebar.frame > 0 then
        -- The skin's frame replaces the border and carries its own corners.
        look.border_size = 0
        look.rounding = 0
    end
    body[#body + 1] = "MESH_LOOK = " .. lua_value(appearance(tokens, parts, look))
    body[#body + 1] = LOOK_APPLY
    local animated = parts.animations and animation_lines(config, look, body)
    if not animated then body[#body + 1] = ANIMATIONS_RESTORE end
    local preamble = {}
    if parts.glass then
        if valid_plugin_path(plugin) then
            preamble[#preamble + 1] = plugin_load_line(plugin)
        end
        glass_lines(config, body)
    else
        body[#body + 1] = GLASS_UNUSED
    end
    if titlebar then
        if bars then
            preamble[#preamble + 1] = plugin_load_line(titlebars)
        end
        body[#body + 1] = "MESH_TITLEBARS = " .. lua_value(titlebar)
        body[#body + 1] = TITLEBARS_APPLY
    end
    local rules, rule_errors = effective_rules(config, tokens)
    local set = parts.rules and rule_set(rules, parts.glass) or { windows = {}, layers = {} }
    body[#body + 1] = "MESH_RULES = " .. lua_value({
        id = checksum(lua_value(set)), windows = set.windows, layers = set.layers,
    })
    body[#body + 1] = RULES_APPLY
    local live = table.concat(body, "\n")
    local file = table.concat(header, "\n") .. "\n"
        .. (#preamble > 0 and (table.concat(preamble, "\n") .. "\n") or "")
        .. live .. "\n"
    local window = { follows_theme = look.follows_theme, theme = look.theme }
    for _, key in PUBLISHED do window[key] = look[key] end
    local published = {}
    for _, rule in rules do
        published[#published + 1] = {
            selector = rule.selector, source = rule.source, enabled = rule.enabled, properties = rule.properties,
            unsupported = rule.properties.titlebar ~= nil and not bars and { "titlebar" } or {},
        }
    end
    return {
        file = file, live = live, binds = binds, bound = bound, parts = parts, window = window,
        rules = published, rule_errors = rule_errors, animated = animated,
    }
end

-- Takes back everything the generated Lua sets, whatever it was.
local UNDO = "MESH_LOOK = {}\n" .. LOOK_APPLY
    .. "\n" .. ANIMATIONS_RESTORE
    .. "\nMESH_RULES = { id = \"none\", windows = {}, layers = {} }\n" .. RULES_APPLY

local DISABLED_FILE = "-- Generated by MESH (@mesh/hyprland-config). The integration is off;\n"
    .. "-- turn it on in MESH settings.\n"

local last_written = nil

local function check_include()
    local result = mesh.exec("sh", { "-c", CHECK_INCLUDE })
    state.config_path = result.stdout or state.config_path
    state.include_installed = result.success == true
end

local function eval(code)
    if code == "" then return true end
    -- hyprctl reads an argument that starts with "-" as a flag, and the code
    -- starts with a comment.
    local result = mesh.exec("hyprctl", { "eval", "\n" .. code })
    if not result.success or not (result.stdout or ""):find("ok", 1, true) then
        return false, (result.stderr ~= "" and result.stderr) or result.stdout or "hyprctl eval failed"
    end
    return true
end

local function unbind_code(keys)
    local lines = {}
    for _, chord in keys do
        lines[#lines + 1] = "hl.unbind(" .. lua_value(chord) .. ")"
    end
    return table.concat(lines, "\n")
end

local function publish(config, generated, theme)
    local own = effective_settings(config).titlebars
    state.titlebars_choice = (own == "on" or own == "off") and own or "theme"
    state.rules = generated.rules
    state.rule_errors = generated.rule_errors
    state.enabled = flag(config, "enabled", false)
    state.window = generated.window
    state.parts = generated.parts
    state.theme = theme
    state.theme_settings = type(config.themes) == "table" and config.themes or {}
    local binds = {}
    for _, bind in generated.binds do
        binds[#binds + 1] = { action = bind.action, label = bind.label, keys = bind.keys, command = bind.command }
    end
    state.binds = binds
end

local function plugin_path(own, search)
    if valid_plugin_path(own) then return own end
    local found = mesh.exec("sh", { "-c", search })
    if found.success and valid_plugin_path(found.stdout) then return found.stdout end
    return ""
end

local function plugin_loaded(name)
    local result = mesh.exec("hyprctl", { "-j", "plugin", "list" })
    if not result.success then return false end
    local ok, plugins = pcall(mesh.json.decode, result.stdout or "")
    if not ok or type(plugins) ~= "table" then return false end
    for _, plugin in plugins do
        if type(plugin) == "table" and type(plugin.name) == "string" and plugin.name:lower() == name then
            return true
        end
    end
    return false
end

-- Provider storage outlives a Hyprland session. A library loaded in an earlier
-- one is still MESH's only when the include, which names it, loaded it again.
local instance = ""

local function owned_plugin(storage, name)
    local path = storage[name .. "_loaded_path"]
    if not valid_plugin_path(path) then return nil end
    if storage[name .. "_loaded_in"] ~= instance and not state.include_installed then return nil end
    return path
end

local function own_plugin(storage, name, path)
    storage[name .. "_loaded_path"] = path
    storage[name .. "_loaded_in"] = path and instance or nil
end

-- Loads hyprglass when the glass part needs it. Returns an error message.
local function ensure_plugin(storage)
    state.glass_loaded = plugin_loaded("hyprglass")
    if state.glass_loaded then return nil end
    if state.glass_plugin == "" then
        return "hyprglass was not found; set glass_plugin to its hyprglass.so"
    end
    local result = mesh.exec("hyprctl", { "plugin", "load", state.glass_plugin })
    state.glass_loaded = result.success == true and plugin_loaded("hyprglass")
    if not state.glass_loaded then
        return "could not load hyprglass: " .. ((result.stderr ~= "" and result.stderr) or result.stdout or "unknown error")
    end
    own_plugin(storage, "glass", state.glass_plugin)
    return nil
end

-- Turns MESH's layer glass off and unloads the plugin when MESH loaded it,
-- so the geometry provider stops reporting compositor refraction.
local function release_plugin(storage)
    eval(GLASS_OFF)
    local path = owned_plugin(storage, "glass")
    if path then mesh.exec("hyprctl", { "plugin", "unload", path }) end
    own_plugin(storage, "glass", nil)
    state.glass_loaded = plugin_loaded("hyprglass")
end

-- Loads mesh-titlebars when the part needs it. Returns an error message.
local function ensure_titlebars(storage)
    state.titlebars_loaded = plugin_loaded("mesh-titlebars")
    if state.titlebars_loaded then return nil end
    if state.titlebars_plugin == "" then
        return "the title bar plugin is not installed; run tools/hyprland-titlebars/install"
    end
    local result = mesh.exec("hyprctl", { "plugin", "load", state.titlebars_plugin })
    state.titlebars_loaded = result.success == true and plugin_loaded("mesh-titlebars")
    if not state.titlebars_loaded then
        return "could not load the title bar plugin: " .. ((result.stderr ~= "" and result.stderr) or result.stdout or "unknown error")
    end
    own_plugin(storage, "titlebars", state.titlebars_plugin)
    return nil
end

local function release_titlebars(storage)
    eval(TITLEBARS_OFF)
    local path = owned_plugin(storage, "titlebars")
    if path then mesh.exec("hyprctl", { "plugin", "unload", path }) end
    own_plugin(storage, "titlebars", nil)
    state.titlebars_loaded = plugin_loaded("mesh-titlebars")
end

-- The animations Hyprland had before MESH replaced them, as `hl.animation`
-- tables, for the first look that sets any. Nothing when they cannot be read:
-- then they return only when Hyprland reloads its configuration.
local ANIMATIONS_GRANT = 'exec.argv:hyprctl:["-j","animations"]'

local function animation_base()
    if not mesh.service.has_capability(ANIMATIONS_GRANT) then return "" end
    local result = mesh.exec("hyprctl", { "-j", "animations" })
    if not result.success then return "" end
    local ok, decoded = pcall(mesh.json.decode, result.stdout or "")
    local reported = ok and type(decoded) == "table" and decoded[1]
    if type(reported) ~= "table" then return "" end
    local by_name = {}
    for _, entry in reported do
        if type(entry) == "table" and type(entry.name) == "string" then by_name[entry.name] = entry end
    end
    local base = {}
    for _, name in ANIMATION_LEAVES do
        local entry = by_name[name]
        if entry and entry.enabled == false then
            base[#base + 1] = { leaf = name, enabled = false }
        elseif entry and type(entry.speed) == "number" and entry.speed > 0 and type(entry.bezier) == "string" then
            -- A MESH curve means the originals are already held, or lost.
            if entry.bezier:sub(1, 5) == "mesh_" then return "" end
            local spring = entry.bezier:match("^spring:(.+)$")
            base[#base + 1] = {
                leaf = name, enabled = true, speed = entry.speed,
                bezier = not spring and entry.bezier or nil, spring = spring,
                style = type(entry.style) == "string" and entry.style ~= "" and entry.style or nil,
            }
        end
    end
    if #base == 0 then return "" end
    return "if MESH_ANIMATION_BASE == nil then MESH_ANIMATION_BASE = " .. lua_value(base) .. " end\n"
end

local pending_notices = {}
local notice_attempts = 0

-- Queues the notice about a missing plugin once per desktop, by the theme's
-- module, until the plugin has been found again.
local function plugin_missing(storage, name, theme)
    state.missing_plugins[#state.missing_plugins + 1] = name
    local desktop = theme:match("^[^:]+") or theme
    local seen = type(storage.plugin_notices) == "table" and storage.plugin_notices or {}
    if type(seen[name]) == "table" and seen[name][desktop] then return end
    pending_notices[name] = desktop
    notice_attempts = 0
end

local function plugin_present(storage, name)
    pending_notices[name] = nil
    local seen = storage.plugin_notices
    if type(seen) ~= "table" or seen[name] == nil then return end
    local rest = {}
    for key, value in seen do if key ~= name then rest[key] = value end end
    storage.plugin_notices = rest
end

-- The notification server may be a module that starts beside this provider, so
-- an unanswered notice is tried again a few times. Returns whether any waits.
local function send_notices(storage, locale)
    notice_attempts += 1
    local language = type(locale) == "string" and locale:match("^%a+") or "en"
    for name, desktop in table.clone(pending_notices) do
        local text = MISSING_PLUGIN[name][language] or MISSING_PLUGIN[name].en
        local ok, reply = pcall(mesh.dbus_call, "session", {
            destination = "org.freedesktop.Notifications",
            path = "/org/freedesktop/Notifications",
            interface = "org.freedesktop.Notifications",
            member = "Notify",
            signature = "susssasa{sv}i",
            args = {
                "MESH", 0, "preferences-desktop-theme", text[1], text[2], mesh.json.decode("[]"),
                { urgency = { signature = "y", value = 1 } }, -1,
            },
        })
        if ok and type(reply) == "table" and reply.success then
            pending_notices[name] = nil
            local seen = {}
            for key, value in type(storage.plugin_notices) == "table" and storage.plugin_notices or {} do seen[key] = value end
            local desktops = {}
            for key, value in type(seen[name]) == "table" and seen[name] or {} do desktops[key] = value end
            desktops[desktop] = true
            seen[name] = desktops
            storage.plugin_notices = seen
        end
    end
    if notice_attempts >= NOTICE_ATTEMPTS then pending_notices = {} end
    return next(pending_notices) ~= nil
end

local function write_file(file)
    local wrote = mesh.exec("sh", { "-c", WRITE, "sh", file })
    if not wrote.success then
        state.applied = false
        state.error = "could not write the Hyprland include: " .. (wrote.stderr or "unknown error")
        log_warn(state.error)
        return false
    end
    last_written = file
    if wrote.stdout and wrote.stdout ~= "" then state.config_path = wrote.stdout end
    return true
end

-- A title bar library Hyprland refused. It is not tried again until title bars
-- are turned off and on, or `apply` runs.
local broken_titlebars = ""

local function sync(self, force)
    local raw = settings()
    local config, theme = effective_settings(raw)
    local shell = type(raw.__shell) == "table" and raw.__shell or {}
    local tokens = shell.theme_tokens
    -- Outside Hyprland the state still follows settings and theme, so
    -- Settings shows the window look that applies once Hyprland runs.
    if not state.available then
        publish(raw, generate_config(raw, tokens), theme)
        return
    end
    state.glass_plugin = plugin_path(config.glass_plugin, FIND_PLUGIN)
    local generated = generate_config(raw, tokens, state.glass_plugin, "")
    local enabled = flag(raw, "enabled", false)
    local glass = enabled and generated.parts.glass
    local titlebars = enabled and generated.parts.titlebars
    state.titlebars_plugin = generated.parts.titlebars and plugin_path(config.titlebars_plugin, FIND_TITLEBARS) or ""
    if force or not titlebars then broken_titlebars = "" end
    if state.titlebars_plugin ~= "" and state.titlebars_plugin ~= broken_titlebars then
        generated = generate_config(raw, tokens, state.glass_plugin, state.titlebars_plugin)
    end
    publish(raw, generated, theme)
    local storage = self.storage
    local previous = type(storage.bound_keys) == "table" and storage.bound_keys or {}

    local file, live
    if enabled then
        file = generated.file
        -- Chords this provider bound before but no longer binds get their
        -- MESH bind removed; Hyprland's own bind returns on the next reload.
        local now = {}
        for _, chord in generated.bound do now[chord] = true end
        local stale = {}
        for _, chord in previous do
            if not now[chord] then stale[#stale + 1] = chord end
        end
        live = unbind_code(stale) .. (#stale > 0 and "\n" or "") .. generated.live
    else
        state.missing_plugins = {}
        if storage.was_enabled ~= true and not force then
            state.applied = false
            return
        end
        file = DISABLED_FILE
        live = unbind_code(previous) .. "\n" .. UNDO
    end
    if file == last_written and not force then return end
    if not write_file(file) then return end
    state.error = ""
    state.missing_plugins = {}
    if flag(config, "live_apply", true) then
        if glass then
            local err = ensure_plugin(storage)
            if err then
                state.error = err
                log_warn(err)
                plugin_missing(storage, "hyprglass", theme)
            else
                plugin_present(storage, "hyprglass")
            end
        elseif storage.glass_was_on == true then
            release_plugin(storage)
        else
            -- A profile switch can replace the provider while Hyprland keeps
            -- the previous Lua globals. Retire only Mesh's active layer rules.
            -- We have no ownership record here, so leave the plugin loaded.
            live = "if MESH_GLASS and MESH_GLASS.on and MESH_GLASS_APPLY then\n"
                .. GLASS_OFF .. "\nend\n" .. live
        end
        if titlebars then
            local err = ensure_titlebars(storage)
            if err then
                state.error = err
                log_warn(err)
                plugin_missing(storage, "mesh-titlebars", theme)
                if state.titlebars_plugin ~= "" then
                    -- A library that does not load draws no frame either.
                    generated = generate_config(raw, tokens, state.glass_plugin, "")
                    publish(raw, generated, theme)
                    live = generated.live
                    if not write_file(generated.file) then return end
                    broken_titlebars = state.titlebars_plugin
                end
            else
                plugin_present(storage, "mesh-titlebars")
            end
        elseif storage.titlebars_were_on == true then
            release_titlebars(storage)
        else
            -- As for glass: another shell's provider may have left them on.
            live = "if MESH_TITLEBARS and MESH_TITLEBARS.enabled and MESH_TITLEBARS_APPLY then\n"
                .. TITLEBARS_OFF .. "\nend\n" .. live
        end
        if generated.animated and enabled then live = animation_base() .. live end
        local ok, err = eval(live)
        if not ok then
            state.error = "hyprctl eval failed: " .. tostring(err)
            log_warn(state.error)
        end
    end
    state.applied = enabled and state.error == ""
    storage.bound_keys = enabled and generated.bound or {}
    storage.was_enabled = enabled
    storage.glass_was_on = glass
    storage.titlebars_were_on = titlebars
end

function start(self)
    if type(mesh.env) == "function" and mesh.service.has_capability("env.read:HYPRLAND_INSTANCE_SIGNATURE") then
        instance = mesh.env("HYPRLAND_INSTANCE_SIGNATURE") or ""
    else
        local detected = mesh.exec("sh", { "-c", DETECT })
        instance = detected.success == true and detected.stdout or ""
    end
    state.available = instance ~= ""
    local config = settings()
    local shell = type(config.__shell) == "table" and config.__shell or {}
    local _, theme = effective_settings(config)
    publish(config, generate_config(config, shell.theme_tokens), theme)
    if not state.available then return end
    check_include()
    state.glass_loaded = plugin_loaded("hyprglass")
    state.titlebars_loaded = plugin_loaded("mesh-titlebars")
    mesh.service.set_poll_interval(APPLY_MS)
end

-- Runs after start and once for every committed settings or theme change.
function on_poll(self)
    mesh.service.set_poll_interval(0)
    sync(self, false)
    if next(pending_notices) == nil then return end
    local shell = settings().__shell
    if send_notices(self.storage, type(shell) == "table" and shell.locale) then
        mesh.service.set_poll_interval(NOTICE_RETRY_MS)
    end
end

function on_command_apply(self)
    if not state.available then return { ok = false, error = "Hyprland is not running" } end
    last_written = nil
    sync(self, true)
    check_include()
    if state.error ~= "" then return { ok = false, error = state.error } end
    return { ok = true }
end

function on_command_install_include(self)
    if not state.available then return { ok = false, error = "Hyprland is not running" } end
    local result = mesh.exec("sh", { "-c", INSTALL_INCLUDE })
    check_include()
    if not result.success then
        local reason = result.code == 3 and "no hyprland.lua (Lua config) found" or (result.stderr or "unknown error")
        state.error = "could not add the include: " .. reason
        return { ok = false, error = state.error }
    end
    return { ok = true }
end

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
-- Window decoration follows the theme's `--window-*` tokens (04 §2.1); the
-- `window` setting holds the user's own values, each of which beats the
-- theme's.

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
    window = {},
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
-- `mesh.surface.aliases`, so a bind follows the active profile.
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
    { id = "window_switcher", label = "Toggle window switcher", command = "surface toggle switcher", keys = "" },
    { id = "inspector", label = "Toggle inspector", command = "surface toggle inspector", keys = "" },
}

local PART_DEFAULTS = { keybinds = true, colors = true, decoration = true, animations = false, rendering = false, glass = false, titlebars = false }

-- Settings a theme override may not change: the master switch stays global.
local THEME_EXEMPT = { enabled = true, themes = true }

-- Layers hyprglass draws for, with their base preset and lens edge at the
-- default 22 px. Contour masking gives every shape MESH paints its own lens;
-- the threshold sits above the theme's shadow alpha and below its glass fill.
-- The dashboard and wallpaper picker raise it past their full-screen dimmers.
local GLASS_LAYERS = {
    ["@mesh/glass-widgets#default"] = { preset = "mesh", edge = 22 },
    ["@mesh/glass-bar#default"] = { preset = "mesh-pill", edge = 12 },
    ["@mesh/glass-dock#default"] = { preset = "mesh-pill", edge = 12 },
    ["@mesh/glass-notifications#default"] = { preset = "mesh", edge = 22 },
    ["@mesh/glass-dashboard#default"] = {
        preset = "mesh-dashboard", edge = 16, threshold = 0.40,
        min_blur = 1.0, extra_blur_passes = 2,
    },
    ["@mesh/settings#default"] = { preset = "mesh", edge = 22 },
    ["@mesh/glass-wallpapers#default"] = { preset = "mesh", edge = 22, threshold = 0.40 },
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

local GLASS_OFF = "MESH_GLASS = { on = false }\nif MESH_GLASS_APPLY then MESH_GLASS_APPLY() end"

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
    ["window.frame.width"] = "0px",
    ["window.titlebar.height"] = "28px",
    ["window.titlebar.skin"] = "none",
    ["window.titlebar.background"] = "var(--color-surface-container-high)",
    ["window.titlebar.background.inactive"] = "var(--color-surface-container)",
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
    if type(value) == "number" then return tostring(value) end
    if type(value) ~= "string" then return nil end
    for _ = 1, 8 do
        if not value:find("var(", 1, true) then return value end
        local missing = false
        value = value:gsub("var%(%s*(%-%-[%w%-]+)%s*,?%s*([^()]-)%)", function(name, fallback)
            local found = names[name]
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
    if type(value) ~= "string" then return nil end
    local body = value:match("cubic%-bezier%((.-)%)")
    if not body then return nil end
    local n = {}
    for part in body:gmatch("[^,%s]+") do
        n[#n + 1] = tonumber(part)
    end
    if #n ~= 4 then return nil end
    return { { n[1], n[2] }, { n[3], n[4] } }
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

local function set_path(root, path, value)
    if value == nil then return end
    local node = root
    for i = 1, #path - 1 do
        node[path[i]] = node[path[i]] or {}
        node = node[path[i]]
    end
    node[path[#path]] = value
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
            command = action.command,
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
    out[#out + 1] = "--##! MESH"
    for _, bind in binds do
        if bind.keys ~= "" then
            local command = bind.program .. " " .. bind.command
            out[#out + 1] = "hl.unbind(" .. lua_value(bind.keys) .. ")"
            out[#out + 1] = "hl.bind(" .. lua_value(bind.keys) .. ", hl.dsp.exec_cmd(" .. lua_value(command)
                .. "), { description = " .. lua_value(bind.label) .. " })"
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

-- Overrides in the `window` setting: each one replaces the theme's value.
WINDOW_KEYS = {
    "rounding", "border_size", "gaps_in", "gaps_out", "active_border", "inactive_border",
    "shadow", "shadow_color", "shadow_range", "blur", "blur_size", "blur_passes",
    "titlebar_height",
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
    local shadow = parse_shadow(read("window.shadow"))
    local blur = number(read("window.blur"))
    return {
        rounding = length(read("window.radius"), 64),
        border_size = length(read("window.border.width"), 16),
        gaps_in = length(read("window.gap.inner"), 64),
        gaps_out = length(read("window.gap.outer"), 128),
        active_border = hypr_color(read("window.border.active")),
        inactive_border = hypr_color(read("window.border.inactive")),
        shadow = shadow ~= nil,
        shadow_shape = shadow,
        shadow_color = (shadow and hypr_color(shadow.color)) or hypr_color(resolve(names, token(tokens, "color.shadow")), 0.35),
        blur = blur ~= nil and blur > 0,
        blur_radius = blur,
    }
end

--- The window look in effect: the theme's, with each value the `window`
--- setting holds laid over it. `follows_theme` is true when it holds none.
function effective_window(config, tokens)
    local look = theme_window(tokens)
    local own = type(config.window) == "table" and config.window or {}
    local follows = true
    for _, key in WINDOW_KEYS do
        if own[key] ~= nil then follows = false end
    end
    look.theme = {
        rounding = look.rounding, border_size = look.border_size, gaps_in = look.gaps_in,
        gaps_out = look.gaps_out, shadow = look.shadow, blur = look.blur,
    }
    look.follows_theme = follows
    look.rounding = override(own, "rounding", 0, 64) and round(override(own, "rounding", 0, 64)) or look.rounding
    look.border_size = override(own, "border_size", 0, 16) and round(override(own, "border_size", 0, 16)) or look.border_size
    look.gaps_in = override(own, "gaps_in", 0, 64) and round(override(own, "gaps_in", 0, 64)) or look.gaps_in
    look.gaps_out = override(own, "gaps_out", 0, 128) and round(override(own, "gaps_out", 0, 128)) or look.gaps_out
    look.active_border = color_override(own, "active_border") or look.active_border
    look.inactive_border = color_override(own, "inactive_border") or look.inactive_border
    look.shadow_color = color_override(own, "shadow_color") or look.shadow_color
    if type(own.shadow) == "boolean" then look.shadow = own.shadow end
    look.shadow_range = override(own, "shadow_range", 0, 200)
    if type(own.blur) == "boolean" then look.blur = own.blur end
    local radius = look.blur_radius or 0
    look.blur_size = override(own, "blur_size", 1, 40) or clamp(math.floor(radius / 3 + 0.5), 1, 40)
    look.blur_passes = override(own, "blur_passes", 1, 6) or (radius > 16 and 3 or 2)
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

--- The style mesh-titlebars draws with, from the theme's `--window-titlebar-*`
--- and `--window-frame-width` tokens. The frame belongs to the skin, so a theme
--- without one gets a bar inside Hyprland's own border.
function titlebar_style(config, tokens, locale)
    local names = css_names(tokens)
    local function read(name)
        local value = token(tokens, name)
        if value == nil then value = WINDOW_DEFAULTS[name] end
        return resolve(names, value)
    end
    local function color(name)
        return hypr_color(resolve(names, token(tokens, name)))
    end
    local own = type(config.window) == "table" and config.window or {}
    local skin = skin_directory(read("window.titlebar.skin"))
    local font = read("window.titlebar.font")
    local exclude = {}
    for _, name in type(config.titlebars_exclude) == "table" and config.titlebars_exclude or {} do
        if type(name) == "string" and name ~= "" then exclude[#exclude + 1] = name end
    end
    local language = type(locale) == "string" and locale:match("^%a+") or "en"
    return {
        enabled = true,
        height = round(override(own, "titlebar_height", 16, 96) or clamp(number(read("window.titlebar.height")) or 28, 16, 96)),
        frame = skin and length(read("window.frame.width"), 24) or 0,
        skin = skin,
        font = type(font) == "string" and font:gsub("[\"']", "") or nil,
        background = hypr_color(read("window.titlebar.background")),
        background_inactive = hypr_color(read("window.titlebar.background.inactive")),
        text = hypr_color(read("window.titlebar.text")),
        text_inactive = hypr_color(read("window.titlebar.text.inactive")),
        text_shadow = hypr_color(read("window.titlebar.text.shadow")),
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

local function appearance(config, tokens, parts, look)
    local values = {}
    if parts.colors then
        set_path(values, { "general", "col", "active_border" }, look.active_border)
        set_path(values, { "general", "col", "inactive_border" }, look.inactive_border)
        set_path(values, { "misc", "background_color" }, hypr_color(token(tokens, "color.background", "color.surface"), 1))
        set_path(values, { "decoration", "shadow", "color" }, look.shadow_color)
    end
    if parts.decoration then
        set_path(values, { "decoration", "rounding" }, look.rounding)
        set_path(values, { "general", "border_size" }, look.border_size)
        set_path(values, { "general", "gaps_in" }, look.gaps_in)
        set_path(values, { "general", "gaps_out" }, look.gaps_out)
        set_path(values, { "decoration", "blur", "enabled" }, look.blur)
        if look.blur then
            set_path(values, { "decoration", "blur", "size" }, math.floor(look.blur_size))
            set_path(values, { "decoration", "blur", "passes" }, math.floor(look.blur_passes))
        end
        set_path(values, { "decoration", "shadow", "enabled" }, look.shadow)
        if look.shadow then
            local range, offset, sharp = shadow_geometry(look.shadow_shape, look.shadow_range)
            set_path(values, { "decoration", "shadow", "range" }, range)
            set_path(values, { "decoration", "shadow", "offset" }, offset)
            set_path(values, { "decoration", "shadow", "sharp" }, sharp)
        end
    end
    if parts.rendering then
        set_path(values, { "decoration", "active_opacity" }, override(config, "active_opacity", 0.1, 1) or 1)
        set_path(values, { "decoration", "inactive_opacity" }, override(config, "inactive_opacity", 0.1, 1) or 1)
        local dim = flag(config, "dim_inactive", false)
        set_path(values, { "decoration", "dim_inactive" }, dim)
        if dim then
            set_path(values, { "decoration", "dim_strength" }, override(config, "dim_strength", 0, 1) or 0.1)
        end
    end
    return values
end

local function animation_lines(config, tokens, out)
    local speed = override(config, "animation_speed", 0.1, 10) or 1
    local curves = {
        mesh_standard = parse_bezier(token(tokens, "animation.curves.bezier.standard")) or { { 0.2, 0 }, { 0, 1 } },
        mesh_decelerate = parse_bezier(token(tokens, "animation.curves.bezier.emphasized-decelerate", "animation.curves.bezier.standard-decelerate"))
            or { { 0.05, 0.7 }, { 0.1, 1 } },
        mesh_accelerate = parse_bezier(token(tokens, "animation.curves.bezier.standard-accelerate")) or { { 0.3, 0 }, { 1, 1 } },
    }
    for _, name in { "mesh_standard", "mesh_decelerate", "mesh_accelerate" } do
        out[#out + 1] = "hl.curve(" .. lua_value(name) .. ", { type = \"bezier\", points = " .. lua_value(curves[name]) .. " })"
    end
    -- Hyprland speeds are in deciseconds.
    local function ds(name, fallback)
        local ms = number(token(tokens, "animation.duration." .. name)) or fallback
        return clamp(ms / 100 / speed, 0.1, 50)
    end
    local leaves = {
        { leaf = "windowsIn", speed = ds("medium", 300), bezier = "mesh_decelerate", style = "popin 85%" },
        { leaf = "windowsOut", speed = ds("short", 200), bezier = "mesh_accelerate", style = "popin 90%" },
        { leaf = "windowsMove", speed = ds("medium", 300), bezier = "mesh_standard", style = "slide" },
        { leaf = "fade", speed = ds("short", 200), bezier = "mesh_standard" },
        { leaf = "border", speed = ds("long", 500), bezier = "mesh_standard" },
        { leaf = "workspaces", speed = ds("long", 500), bezier = "mesh_decelerate", style = "slide" },
    }
    for _, leaf in leaves do
        leaf.enabled = true
        out[#out + 1] = "hl.animation(" .. lua_value(leaf):gsub("\n%s*", " ") .. ")"
    end
end

local function rule_lines(out)
    -- MESH animates its own surfaces; a compositor layer animation would play
    -- on top. Surfaces that opt into blur carry a `:blur` namespace suffix.
    out[#out + 1] = "hl.layer_rule({ match = { namespace = \"^@mesh/.*$\" }, no_anim = true })"
    out[#out + 1] = "hl.layer_rule({ match = { namespace = \"^@mesh/.*:blur$\" }, blur = true, ignore_alpha = 0 })"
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
    -- A theme's window values lie over the profile's one by one.
    if type(config.window) == "table" and type(overrides.window) == "table" then
        local window = {}
        for key, value in config.window do window[key] = value end
        for key, value in overrides.window do window[key] = value end
        merged.window = window
    end
    return merged, theme
end

--- Builds the Hyprland Lua for `config` (the provider settings) and `tokens`
--- (the active theme's token map). Returns `{ file, live, binds, bound,
--- parts, window }`:
--- `file` is the include written to disk; `live` is what `hyprctl eval`
--- applies (the same minus rules, which Hyprland only appends, and the
--- startup plugin load); `bound` lists the chords the binds take; `window`
--- is the window look in effect beside the theme's. With the `glass` part on,
--- `plugin` is the hyprglass library the include loads, and with `titlebars`
--- on, `titlebars` is the mesh-titlebars library.
function generate_config(config, tokens, plugin, titlebars)
    config = effective_settings(config)
    local parts = {}
    for name, default in PART_DEFAULTS do
        parts[name] = flag(config, name, default)
    end
    local binds = effective_binds(config)
    local shell = type(config.__shell) == "table" and config.__shell or {}
    local header = {
        "-- Generated by MESH (@mesh/hyprland-config). MESH rewrites this file;",
        "-- change these values in MESH settings instead.",
        "-- Theme: " .. tostring(shell.theme or "unknown") .. " (" .. tostring(shell.theme_color_scheme or shell.theme_mode or "default") .. ")",
    }
    local body, bound = {}, {}
    if parts.keybinds then
        keybind_lines(binds, body, bound)
    end
    local look = effective_window(config, tokens)
    local titlebar = parts.titlebars and titlebar_style(config, tokens, shell.locale) or nil
    if titlebar and titlebar.frame > 0 then
        -- The skin's frame replaces the border and carries its own corners.
        look.border_size = 0
        look.rounding = 0
    end
    local values = appearance(config, tokens, parts, look)
    if next(values) ~= nil then
        body[#body + 1] = "hl.config(" .. lua_value(values) .. ")"
    end
    if parts.animations then
        animation_lines(config, tokens, body)
    end
    local preamble = {}
    if parts.glass then
        if valid_plugin_path(plugin) then
            preamble[#preamble + 1] = plugin_load_line(plugin)
        end
        glass_lines(config, body)
    end
    if titlebar then
        if valid_plugin_path(titlebars) then
            preamble[#preamble + 1] = plugin_load_line(titlebars)
        end
        body[#body + 1] = "MESH_TITLEBARS = " .. lua_value(titlebar)
        body[#body + 1] = TITLEBARS_APPLY
    end
    local rules = {}
    if parts.rendering then
        rule_lines(rules)
    elseif parts.glass then
        rules[#rules + 1] = 'hl.layer_rule({ match = { namespace = "^@mesh/compact-controls#.*$" }, no_anim = true })'
    end
    local live = table.concat(body, "\n")
    local file = table.concat(header, "\n") .. "\n"
        .. (#preamble > 0 and (table.concat(preamble, "\n") .. "\n") or "")
        .. live .. (#rules > 0 and ("\n" .. table.concat(rules, "\n")) or "") .. "\n"
    local window = {
        follows_theme = look.follows_theme,
        rounding = look.rounding,
        border_size = look.border_size,
        gaps_in = look.gaps_in,
        gaps_out = look.gaps_out,
        shadow = look.shadow,
        blur = look.blur,
        titlebar_height = titlebar and titlebar.height or nil,
        theme = look.theme,
    }
    return { file = file, live = live, binds = binds, bound = bound, parts = parts, window = window }
end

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
    storage.glass_loaded_path = state.glass_plugin
    return nil
end

-- Turns MESH's layer glass off and unloads the plugin when MESH loaded it,
-- so the geometry provider stops reporting compositor refraction.
local function release_plugin(storage)
    eval(GLASS_OFF)
    local path = storage.glass_loaded_path
    if type(path) == "string" and valid_plugin_path(path) then
        mesh.exec("hyprctl", { "plugin", "unload", path })
    end
    storage.glass_loaded_path = nil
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
    storage.titlebars_loaded_path = state.titlebars_plugin
    return nil
end

local function release_titlebars(storage)
    eval(TITLEBARS_OFF)
    local path = storage.titlebars_loaded_path
    if type(path) == "string" and valid_plugin_path(path) then
        mesh.exec("hyprctl", { "plugin", "unload", path })
    end
    storage.titlebars_loaded_path = nil
    state.titlebars_loaded = plugin_loaded("mesh-titlebars")
end

local function sync(self, force)
    local raw = settings()
    local config, theme = effective_settings(raw)
    local shell = type(raw.__shell) == "table" and raw.__shell or {}
    -- Outside Hyprland the state still follows settings and theme, so
    -- Settings shows the window look that applies once Hyprland runs.
    if not state.available then
        publish(raw, generate_config(raw, shell.theme_tokens), theme)
        return
    end
    state.glass_plugin = plugin_path(config.glass_plugin, FIND_PLUGIN)
    state.titlebars_plugin = flag(config, "titlebars", false) and plugin_path(config.titlebars_plugin, FIND_TITLEBARS) or ""
    local generated = generate_config(raw, shell.theme_tokens, state.glass_plugin, state.titlebars_plugin)
    publish(raw, generated, theme)
    local storage = self.storage
    local previous = type(storage.bound_keys) == "table" and storage.bound_keys or {}
    local glass = state.enabled and generated.parts.glass
    local titlebars = state.enabled and generated.parts.titlebars

    local file, live
    if state.enabled then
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
        if storage.was_enabled ~= true and not force then
            state.applied = false
            return
        end
        file = DISABLED_FILE
        live = unbind_code(previous)
    end
    if file == last_written and not force then return end

    local wrote = mesh.exec("sh", { "-c", WRITE, "sh", file })
    if not wrote.success then
        state.applied = false
        state.error = "could not write the Hyprland include: " .. (wrote.stderr or "unknown error")
        log_warn(state.error)
        return
    end
    last_written = file
    if wrote.stdout and wrote.stdout ~= "" then state.config_path = wrote.stdout end
    state.error = ""
    if flag(config, "live_apply", true) then
        if glass then
            local err = ensure_plugin(storage)
            if err then
                state.error = err
                log_warn(err)
            end
        elseif storage.glass_was_on == true then
            release_plugin(storage)
        elseif state.enabled then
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
            end
        elseif storage.titlebars_were_on == true then
            release_titlebars(storage)
        elseif state.enabled then
            -- As for glass: another shell's provider may have left them on.
            live = "if MESH_TITLEBARS and MESH_TITLEBARS.enabled and MESH_TITLEBARS_APPLY then\n"
                .. TITLEBARS_OFF .. "\nend\n" .. live
        end
        local ok, err = eval(live)
        if not ok then
            state.error = "hyprctl eval failed: " .. tostring(err)
            log_warn(state.error)
        end
    end
    state.applied = state.enabled and state.error == ""
    storage.bound_keys = state.enabled and generated.bound or {}
    storage.was_enabled = state.enabled
    storage.glass_was_on = glass
    storage.titlebars_were_on = titlebars
end

function start(self)
    local detected = mesh.exec("sh", { "-c", DETECT })
    state.available = detected.success == true and (detected.stdout or "") ~= ""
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

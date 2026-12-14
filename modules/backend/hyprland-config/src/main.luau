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
    { id = "inspector", label = "Toggle inspector", command = "surface toggle inspector", keys = "" },
}

local PART_DEFAULTS = { keybinds = true, colors = true, decoration = true, animations = false, rendering = false, glass = false }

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

local function hex2(value)
    return string.format("%02x", clamp(math.floor(value + 0.5), 0, 255))
end

-- CSS color -> { r, g, b, a } in 0..255, or nil for anything else.
function parse_color(value)
    if type(value) ~= "string" then return nil end
    value = value:match("^%s*(.-)%s*$"):lower()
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

-- `0 10px 30px rgba(...)` -> offset, blur range and color.
local function parse_shadow(value)
    if type(value) ~= "string" then return nil end
    local color = value:match("(rgba?%b())") or value:match("(#%x+)")
    local rest = color and value:gsub("rgba?%b()", ""):gsub("#%x+", "") or value
    local lengths = {}
    for length in rest:gmatch("%-?[%d%.]+") do
        lengths[#lengths + 1] = tonumber(length)
    end
    if #lengths < 2 then return nil end
    return { x = lengths[1], y = lengths[2], blur = lengths[3] or 0, color = color }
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

local function appearance(config, tokens, parts)
    local values = {}
    if parts.colors then
        local active = color_override(config, "active_border")
            or hypr_color(token(tokens, "color.primary"), 0.8)
        local inactive = color_override(config, "inactive_border")
            or hypr_color(token(tokens, "color.outline-variant", "color.outline"), 0.5)
        set_path(values, { "general", "col", "active_border" }, active)
        set_path(values, { "general", "col", "inactive_border" }, inactive)
        set_path(values, { "misc", "background_color" }, hypr_color(token(tokens, "color.background", "color.surface"), 1))
        local shadow = parse_shadow(token(tokens, "shadow.umbra.lg", "shadow.umbra.md"))
        local shadow_color = color_override(config, "shadow_color")
            or (shadow and hypr_color(shadow.color))
            or hypr_color(token(tokens, "color.shadow"), 0.35)
        set_path(values, { "decoration", "shadow", "color" }, shadow_color)
    end
    if parts.decoration then
        local rounding = override(config, "rounding", 0, 64)
            or (number(token(tokens, "radius.lg")) and clamp(number(token(tokens, "radius.lg")), 0, 64))
        set_path(values, { "decoration", "rounding" }, rounding and math.floor(rounding + 0.5))
        local border = override(config, "border_size", 0, 16)
            or (number(token(tokens, "border.width.thin")) and clamp(number(token(tokens, "border.width.thin")), 0, 16))
        set_path(values, { "general", "border_size" }, border and math.floor(border + 0.5))
        local gaps_in = override(config, "gaps_in", 0, 64) or number(token(tokens, "spacing.xs"))
        local gaps_out = override(config, "gaps_out", 0, 128) or number(token(tokens, "spacing.sm"))
        set_path(values, { "general", "gaps_in" }, gaps_in and math.floor(gaps_in + 0.5))
        set_path(values, { "general", "gaps_out" }, gaps_out and math.floor(gaps_out + 0.5))
        local radius = number(token(tokens, "effect.backdrop.blur.surface.radius"))
        local blur_size = override(config, "blur_size", 1, 40) or (radius and clamp(math.floor(radius / 3 + 0.5), 1, 40)) or 8
        local blur_passes = override(config, "blur_passes", 1, 6) or ((radius and radius > 16) and 3 or 2)
        set_path(values, { "decoration", "blur", "enabled" }, true)
        set_path(values, { "decoration", "blur", "size" }, math.floor(blur_size))
        set_path(values, { "decoration", "blur", "passes" }, math.floor(blur_passes))
        local shadow = parse_shadow(token(tokens, "shadow.umbra.lg", "shadow.umbra.md"))
        set_path(values, { "decoration", "shadow", "enabled" }, true)
        local range = override(config, "shadow_range", 0, 200) or (shadow and shadow.blur)
        set_path(values, { "decoration", "shadow", "range" }, range and math.floor(range + 0.5))
        if shadow then
            set_path(values, { "decoration", "shadow", "offset" }, { math.floor(shadow.x + 0.5), math.floor(shadow.y + 0.5) })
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
    out[#out + 1] = "hl.layer_rule({ match = { namespace = \"^@mesh/\" }, no_anim = true })"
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
-- the provider loads it with `hyprctl plugin load` before applying.
local function plugin_load_line(path)
    return "if hl.plugin and not hl.plugin.hyprglass and hl.plugin.load then pcall(hl.plugin.load, "
        .. lua_value(path) .. ") end"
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
    return merged, theme
end

--- Builds the Hyprland Lua for `config` (the provider settings) and `tokens`
--- (the active theme's token map). Returns `{ file, live, binds, bound }`:
--- `file` is the include written to disk; `live` is what `hyprctl eval`
--- applies (the same minus rules, which Hyprland only appends, and the
--- startup plugin load); `bound` lists the chords the binds take. With the
--- `glass` part on, `plugin` is the hyprglass library the include loads.
function generate_config(config, tokens, plugin)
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
    local values = appearance(config, tokens, parts)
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
    local rules = {}
    if parts.rendering then
        rule_lines(rules)
    end
    local live = table.concat(body, "\n")
    local file = table.concat(header, "\n") .. "\n"
        .. (#preamble > 0 and (table.concat(preamble, "\n") .. "\n") or "")
        .. live .. (#rules > 0 and ("\n" .. table.concat(rules, "\n")) or "") .. "\n"
    return { file = file, live = live, binds = binds, bound = bound, parts = parts }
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
    local result = mesh.exec("hyprctl", { "eval", code })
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
    state.parts = generated.parts
    state.theme = theme
    state.theme_settings = type(config.themes) == "table" and config.themes or {}
    local binds = {}
    for _, bind in generated.binds do
        binds[#binds + 1] = { action = bind.action, label = bind.label, keys = bind.keys, command = bind.command }
    end
    state.binds = binds
end

local function plugin_path(config)
    if valid_plugin_path(config.glass_plugin) then return config.glass_plugin end
    local found = mesh.exec("sh", { "-c", FIND_PLUGIN })
    if found.success and valid_plugin_path(found.stdout) then return found.stdout end
    return ""
end

local function plugin_loaded()
    local result = mesh.exec("hyprctl", { "-j", "plugin", "list" })
    if not result.success then return false end
    local ok, plugins = pcall(mesh.json.decode, result.stdout or "")
    if not ok or type(plugins) ~= "table" then return false end
    for _, plugin in plugins do
        if type(plugin) == "table" and type(plugin.name) == "string" and plugin.name:lower() == "hyprglass" then
            return true
        end
    end
    return false
end

-- Loads hyprglass when the glass part needs it. Returns an error message.
local function ensure_plugin(storage)
    state.glass_loaded = plugin_loaded()
    if state.glass_loaded then return nil end
    if state.glass_plugin == "" then
        return "hyprglass was not found; set glass_plugin to its hyprglass.so"
    end
    local result = mesh.exec("hyprctl", { "plugin", "load", state.glass_plugin })
    state.glass_loaded = result.success == true and plugin_loaded()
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
    state.glass_loaded = plugin_loaded()
end

local function sync(self, force)
    if not state.available then return end
    local raw = settings()
    local config, theme = effective_settings(raw)
    local shell = type(raw.__shell) == "table" and raw.__shell or {}
    state.glass_plugin = plugin_path(config)
    local generated = generate_config(raw, shell.theme_tokens, state.glass_plugin)
    publish(raw, generated, theme)
    local storage = self.storage
    local previous = type(storage.bound_keys) == "table" and storage.bound_keys or {}
    local glass = state.enabled and generated.parts.glass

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
    state.glass_loaded = plugin_loaded()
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

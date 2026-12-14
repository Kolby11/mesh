# Compositor integration (Hyprland)

MESH cannot grab global keys. Your compositor owns them, and MESH can do two
things with Hyprland:

1. **Compositor binds reach the shell.** Hyprland runs `mesh-shell`, which
   sends a command over the shell's IPC socket.
2. **Generated configuration.** The `@mesh/hyprland-config` backend writes a
   Lua include with MESH binds and appearance taken from the active MESH
   theme, and rewrites it whenever the theme, mode or its settings change.

Both are opt-in; the `@mesh/glass` shell turns them on for itself. With the
integration off, MESH writes nothing to Hyprland.

## Binding keys by hand

Bind an alias, not a module id, so the bind keeps working when you switch
profiles:

```lua
hl.bind("SUPER + D", hl.dsp.exec_cmd("mesh-shell surface toggle launcher"), { description = "Launcher" })
hl.bind("SUPER + A", hl.dsp.exec_cmd("mesh-shell surface toggle control-center"))
hl.bind("CTRL + SUPER + P", hl.dsp.exec_cmd("mesh-shell profile next"))
```

`mesh-shell surface show|hide|toggle|focus <name>` accepts an instance id
(`@mesh/settings#default`), a module id (`@mesh/settings`) or an alias. The
shipped aliases are `launcher`, `control-center`, `notifications`, `session`,
`settings`, `keybinds`, `cheatsheet`, `wallpapers`, `bar`, `inspector` and
`layout-editor`. A profile that has no surface with an alias ignores the
command. `mesh-shell keys help` toggles the keybind help window.

## Generated configuration

Turn it on in **Settings → Keyboard → Compositor (Hyprland)**, or in the
settings file:

```json
"@mesh/hyprland-config": { "enabled": true }
```

The settings UI writes the active profile's settings; put the namespace in
the shared settings file to use the same values in every profile. The backend
runs in every shipped composition that uses the Hyprland providers.

While it is enabled, the backend:

- writes `~/.config/hypr/mesh/generated.lua` (under `$XDG_CONFIG_HOME` when
  set) and replaces it atomically on every change;
- applies the same Lua at once with `hyprctl eval` when `live_apply` is on
  (default);
- with **Load from hyprland.lua** (`mesh.compositor.install_include`),
  appends one guarded `dofile` line to `~/.config/hypr/hyprland.lua`, so
  Hyprland loads the file on start and after `hyprctl reload`. Without that
  line the live values last until the next reload. Delete the two added lines
  to undo it. MESH edits no other file of yours.

The file loads last, so its values win over earlier ones. Each MESH bind first
runs `hl.unbind` on its chord, replacing what your config bound there.

### Parts

| Setting | Default | What it writes |
| ------- | ------- | -------------- |
| `keybinds` | on | One bind per `bind_*` setting, plus `extra_binds` |
| `colors` | on | Active and inactive border, shadow and background colors |
| `decoration` | on | Rounding, border width, gaps, blur size and passes, shadow range and offset |
| `animations` | off | `mesh_standard`/`mesh_decelerate`/`mesh_accelerate` curves and window, fade, border and workspace animations |
| `rendering` | off | Window opacity, dimming, and layer rules: no compositor animation on `@mesh/*` surfaces and blur on `:blur` surfaces |
| `glass` | off (on in `@mesh/glass`) | Loads the hyprglass plugin, defines the `mesh` presets and binds MESH's glass layers to them |

Rules from `rendering` reach Hyprland only through the include, on the next
start or reload, because Hyprland adds rules rather than replacing them.

### Liquid glass (hyprglass)

The `glass` part draws real refraction behind MESH's glass surfaces with the
[hyprglass](https://github.com/hyprnux/hyprglass) plugin. The `@mesh/glass`
shell depends on `@mesh/hyprland-config` and turns `enabled` and `glass` on in
its own settings, so it brings the glass with it; other shells leave it off.

While `glass` is on, the provider:

- finds `hyprglass.so` (`glass_plugin`, else `$HYPRGLASS_PLUGIN`,
  `/run/current-system/sw/lib`, the per-user and `~/.nix-profile` NixOS
  profiles, `/usr/lib/hyprland/plugins`) and loads it with
  `hyprctl plugin load` when it is not loaded; the include loads it through
  `hl.plugin.load` when Hyprland starts;
- writes the presets `mesh` (cards), `mesh-pill` (bar and dock) and
  `mesh-dashboard`, turns hyprglass off for windows (they keep Hyprland's
  blur) and binds each MESH glass layer in `contour` mask mode.

Turning `glass` off, or the whole integration, switches the layer glass off
and unloads the plugin if MESH loaded it. A plugin your own config loaded stays
loaded with MESH's layers dark.

| Setting | Default | Meaning |
| ------- | ------- | ------- |
| `glass_blur` | 0.15 | Base blur strength, 0–2 |
| `glass_refraction` | 0.4 | Base refraction strength, 0–1 |
| `glass_edge` | 22 | Card lens band in pixels; pills (12) and the dashboard (16) scale with it |
| `glass_plugin` | found | Path to `hyprglass.so` |

The Glass bar's blur and liquid strength still apply on top, through
`mesh.wm.set_glass_strength`: `@mesh/hyprland-wm` sets `MESH_GLASS_STRENGTH`
in Hyprland's Lua state and calls the `MESH_GLASS_APPLY()` the include
defines, so both providers share one preset and layer list. Without the glass
part those calls do nothing.

### Per-shell and per-theme settings

The values above are stored per shell: Settings writes the active profile,
and a composition seeds its own defaults (`compose.settings`). For values that
should follow a theme rather than a shell, put them under `themes`, keyed by
theme id; they apply while that theme is active and lie over the profile's
values. Any setting except `enabled` can be overridden there, binds included:

```json
"@mesh/hyprland-config": {
  "enabled": true,
  "themes": {
    "@mesh/liquid-glass:liquid-glass": { "glass": true, "rounding": 22, "bind_launcher": "SUPER + Space" },
    "@mesh/amber-crt:amber-crt": { "glass": false, "rounding": 0 }
  }
}
```

In **Settings → Keyboard → Compositor**, **Only for this theme** sends the
card's edits to the active theme's entry, and **Clear this theme's settings**
removes it.

### Theme mapping

| Hyprland value | Theme token |
| -------------- | ----------- |
| `general.col.active_border` | `--color-primary` at 80 % alpha |
| `general.col.inactive_border` | `--color-outline-variant` at 50 % alpha |
| `misc.background_color` | `--color-background` |
| `decoration.shadow` | `--shadow-umbra-lg` (offset, blur, color) |
| `decoration.rounding` | `--radius-lg` |
| `general.border_size` | `--border-width-thin` |
| `general.gaps_in` / `gaps_out` | `--spacing-xs` / `--spacing-sm` |
| `decoration.blur` | `--effect-backdrop-blur-surface-radius` |
| curves and speeds | `--animation-curves-bezier-*`, `--animation-duration-*` |

Every value has an override setting (`rounding`, `border_size`, `gaps_in`,
`gaps_out`, `active_border`, `inactive_border`, `shadow_color`,
`shadow_range`, `blur_size`, `blur_passes`, `active_opacity`,
`inactive_opacity`, `dim_inactive`, `dim_strength`, `animation_speed`). Unset
values follow the theme.

### Binds

| Setting | Default | Runs |
| ------- | ------- | ---- |
| `bind_launcher` | `SUPER + D` | `mesh-shell surface toggle launcher` |
| `bind_control_center` | `SUPER + A` | `surface toggle control-center` |
| `bind_notifications` | `SUPER + SHIFT + N` | `surface toggle notifications` |
| `bind_cheatsheet` | `SUPER + Slash` | `surface toggle cheatsheet` |
| `bind_keybinds` | `SUPER + F1` | `keys help` |
| `bind_settings` | `SUPER + I` | `surface toggle settings` |
| `bind_session` | `SUPER + Escape` | `surface toggle session` |
| `bind_wallpapers` | `CTRL + SUPER + T` | `surface toggle wallpapers` |
| `bind_bar` | `SUPER + J` | `surface toggle bar` |
| `bind_profile_next` | `CTRL + SUPER + P` | `profile next` |
| `bind_inspector` | empty | `surface toggle inspector` |

An empty value leaves the action unbound. `extra_binds` adds more:

```json
"@mesh/hyprland-config": {
  "enabled": true,
  "bind_launcher": "SUPER + Space",
  "extra_binds": { "SUPER + O": "surface toggle @mesh/glass-widgets" }
}
```

Chords may contain only letters, digits, spaces, `+`, `_`, `:`, `-` and `.`;
`mesh-shell` arguments only letters, digits, spaces and `@/#:._-`. Anything
else is dropped. `command` names the `mesh-shell` executable when it is not on
Hyprland's `PATH`.

### Turning it off

Turning `enabled` off writes a stub file and removes MESH's binds live. Other
values stay until Hyprland reloads, which restores your own configuration.

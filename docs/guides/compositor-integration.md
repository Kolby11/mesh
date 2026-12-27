# Compositor integration (Hyprland)

MESH cannot grab global keys. Your compositor owns them, and MESH can do two
things with Hyprland:

1. **Compositor binds reach the shell.** Hyprland runs `mesh-shell`, which
   sends a command over the shell's IPC socket.
2. **Generated configuration.** The `@mesh/hyprland-config` backend writes a
   Lua include with MESH binds and appearance taken from the active MESH
   theme, and rewrites it whenever the theme, mode or its settings change.

Both are opt-in per shell. Every shipped shell turns the generated
configuration on for window colors and decoration, so switching shells
switches the window look; only `@mesh/glass` (and the shells extending it)
also binds keys and drives liquid glass. With the integration off, MESH writes
nothing to Hyprland.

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
`settings`, `keybinds`, `cheatsheet`, `wallpapers`, `bar`, `switcher`,
`inspector` and `layout-editor`. A profile that has no surface with an alias ignores the
command. `mesh-shell action <surface> <action>` runs an action a module
declares, which reaches one panel of a surface that has many
([module actions](../spec/11-automation-ipc.md#44-module-actions)).
`mesh-shell keys help` toggles the keyboard shortcuts window. Select an
action and press a chord to pin it. Escape cancels recording. Reset restores
one shortcut. **Reassign automatic keys** keeps your custom shortcuts and
chooses fresh keys from the order in Settings → Keyboard.

For hints on a visible Settings window, a Hyprland Lua binding can run

```lua
hl.bind("SUPER + H", hl.dsp.exec_cmd("mesh-shell keys hints-toggle @mesh/settings"))
```

Omit the surface to target the MESH surface that already has the keyboard.
For separate press and release actions use `mesh-shell keys hints show`
and `mesh-shell keys hints hide`. Inside a MESH surface, Ctrl+H shows the
same hints. Settings → Keyboard controls hold or toggle behavior and which
corner of each control holds its key cap.

### Native action binds

For declared module actions on Hyprland, bind directly to a global shortcut
to avoid starting the CLI on each press. For example, on Island:

```lua
hl.bind("SUPER + S", hl.dsp.global("mesh:search"))
```

`mesh:search` follows whichever single root offers the action. To keep the
binding specific to one root or disambiguate multiple roots, use
`mesh:<surface-id>.search` with that root's exact instance id.
Inspect the registrations with `hyprctl globalshortcuts`. If unavailable,
use the CLI action bind above. Choose one binding for each chord.

## Generated configuration

Turn it on or off in **Settings → Appearance → Windows** or
**Settings → Keyboard → Compositor (Hyprland)**, or in the settings file:

```json
"@mesh/hyprland-config": { "enabled": true }
```

The settings UI writes the active profile's settings; put the namespace in
the shared settings file to use the same values in every profile. The
`@mesh/host-hyprland` machine preset starts the backend as a background
service. A shell can seed its own preferences in `compose.settings`, for
example `{"enabled": true, "keybinds": false}`
(`@mesh/glass`: `{"enabled": true, "glass": true}`, keybinds on).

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

The loader line sits at the end of `hyprland.lua`, so the include runs after
your own settings and its values win over them; anything you set after that
line, or in a file sourced after it, wins over MESH. Live, `hyprctl eval` sets
the same values on top of whatever Hyprland holds. MESH sets only the values
its parts list below; everything else stays yours. Each MESH bind first runs
`hl.unbind` on its chord, replacing what your config bound there.

### Parts

| Setting | Default | What it writes |
| ------- | ------- | -------------- |
| `keybinds` | on | One bind per `bind_*` setting, plus `extra_binds` |
| `colors` | on | Active and inactive border, shadow and background colors |
| `decoration` | on | Rounding, border width, gaps, blur, shadow, opacity and dimming |
| `animations` | on | Window open and close, fade, border and workspace animations with one `mesh_window` curve |
| `rules` | on | [Window rules](#window-rules), and blur behind MESH surfaces that ask for it (`:blur`) while `glass` is off |
| `glass` | off (on in `@mesh/glass`) | Loads the hyprglass plugin, defines the `mesh` presets and binds MESH's glass layers to them |

Title bars are a value of the window look, not a part: see [Title bars](#title-bars).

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
loaded with MESH's layers dark. While the integration is on without `glass`,
the include keeps hyprglass's layer glass off for every layer, also after a
Hyprland reload, because other themes' shadows would refract as glass.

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

### Title bars

Title bars give every Hyprland window a title bar with the
application's icon, the window's name and minimize, maximize and close
buttons. It needs the `mesh-titlebars` plugin, which is built from this
repository for the Hyprland you run:

```sh
./tools/hyprland-titlebars/install
```

Run it again after a Hyprland update; a plugin built for another version is
refused. The bars appear in every theme or shell that asks for them. **Settings →
Appearance → Windows → Title bars** gives every desktop bars (Always) or none
(Never). When a desktop asks for bars and the plugin is missing or does not
load, one notification says what to install; it is not repeated for that theme
until the plugin has been found again. The same holds for hyprglass.

| On the bar | Does |
| ---------- | ---- |
| Drag | Moves the window as Hyprland's own move bind does; a maximized one stays put |
| Double click | Maximizes or restores |
| Click the icon, or right click anywhere | Opens the window menu: restore, minimize, maximize, float, always on top, close |
| Double click the icon | Closes the window |
| Arrow keys, Enter, Escape | Work the open menu |

Minimized windows wait on the hidden workspace `special:minimized`. A taskbar
or the window switcher brings one back through `mesh.wm.focus_window`; without
either, `hyprctl dispatch 'hl.dsp.workspace.toggle_special("minimized")'` shows them.

The look is the theme's `--window-titlebar-*` and `--window-frame-width` tokens
([04 §2.1](../spec/04-styling.md)): a drawn bar with glyph, boxed, round or
text buttons on either side, or a skin of images. A skin's frame replaces
Hyprland's border and corner rounding while the plugin draws it.

| Theme or shell | Bars |
| -------------- | ---- |
| `@mesh/windows-xp` | Image skins of its seven schemes |
| `@mesh/frutiger-aero` (Aero shell) | Glossy bar with gel buttons, drawn by `tools/hyprland-titlebars/skins/aero.py` |
| `@mesh/amber-crt`, `@mesh/phosphor`, `@mesh/prompt` | Text-mode bars with `[_][+][x]` |
| `@mesh/frost`, `@mesh/tapedeck` | Pale gloss gradient; brushed metal with boxed buttons |
| Macshell, Lickintosh | Centered title, round buttons on the left, set by the shell |

| Setting | Default | Meaning |
| ------- | ------- | ------- |
| `titlebars` | `theme` | `theme`, `on` or `off` |
| `window.titlebar_*` | theme | One value of the look, e.g. `titlebar_height` (16–96), `titlebar_buttons` (`left`, `right`), `titlebar_button_shape` (`glyph`, `box`, `dot`, `text`) |
| `titlebars_exclude` | `[]` | Window classes that get no bar |
| `titlebars_plugin` | found | Path to `mesh-titlebars.so`; otherwise `$XDG_DATA_HOME/mesh/hyprland/lib`, the NixOS profiles and `/usr/lib/hyprland/plugins` |

Without bars the plugin is unloaded if MESH loaded it.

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
    "@mesh/liquid-glass:liquid-glass": { "glass": true, "window": { "rounding": 22 }, "bind_launcher": "SUPER + Space" },
    "@mesh/amber-crt:amber-crt": { "glass": false, "window": { "gaps_out": 0 } }
  }
}
```

In **Settings → Keyboard → Compositor**, **Only for this theme** sends the
card's edits to the active theme's entry, and **Clear this theme's settings**
removes it.

### Window look

Window decoration comes from the theme's window look, the `--window-*`
tokens of [04 §2.1](../spec/04-styling.md#21-semantic-token-contract). A theme
that sets none gets the contract defaults, which reproduce the older mapping
(`--radius-lg`, `--border-width-thin`, `--spacing-xs`/`sm`, the primary and
outline-variant colors at 80 % and 50 %, `--shadow-umbra-lg`, the surface
backdrop blur).

| Hyprland value | Theme token |
| -------------- | ----------- |
| `decoration.rounding` | `--window-radius` |
| `general.border_size` | `--window-border-width` |
| `general.col.active_border` / `inactive_border` | `--window-border-active` / `--window-border-inactive` |
| `general.gaps_in` / `gaps_out` | `--window-gap-inner` / `--window-gap-outer` |
| `decoration.shadow` | `--window-shadow`: `none` turns it off; a zero blur gives a `sharp` shadow whose range and offset show the CSS offset below and right of the window |
| `decoration.blur` | `--window-blur`: `0` turns it off, otherwise size and passes follow the radius |
| `decoration.active_opacity` / `inactive_opacity` | `--window-opacity-active` / `--window-opacity-inactive`; `1` keeps Hyprland's value |
| `decoration.dim_inactive`, `dim_strength` | `--window-dim-inactive`; `0` keeps Hyprland's value |
| `windowsIn`, `windowsOut`, `workspaces` and the fades | `--window-animation-open`, `-close`, `-workspace`, `-duration`, `-curve`; `auto` keeps Hyprland's animation |
| `misc.background_color` | `--color-background` |

Shipped themes set it to match their art: the terminal, paper, print and
ledger themes draw square windows with solid rules and no shadow or blur;
glass and Material-surface themes keep the rounded defaults.

Every value has three layers, each replacing single values of the one before:

1. the theme's tokens;
2. the shell's `shell_window`, which a composition seeds in `compose.settings`
   when its windows differ from its theme's (Macshell's left-side buttons);
3. your `window`.

An empty `window` follows theme and shell again. **Settings → Appearance →
Windows** edits corner radius, border width, gaps, title bar height and button
side there, with **Follow the theme** clearing it:

```json
"@mesh/hyprland-config": {
  "enabled": true,
  "window": { "rounding": 0, "border_size": 2, "opacity_inactive": 0.95, "animation_open": "pop" }
}
```

`window` and `shell_window` take `rounding`, `border_size`, `gaps_in`,
`gaps_out`, `active_border`, `inactive_border`, `shadow` (boolean),
`shadow_color`, `shadow_range`, `blur` (boolean), `blur_size`, `blur_passes`,
`opacity` and `opacity_inactive` (0.4–1), `dim` (0–0.8), `animation_open` and
`animation_close` (`none`, `fade`, `pop`, `slide`, `genie`),
`animation_workspace` (`none`, `fade`, `slide`, `slide-vertical`,
`slide-fade`), `animation_duration` (milliseconds), `animation_curve` and the
`titlebar` values. A value may name a theme role, such as
`"titlebar_background": "var(--color-surface-container)"`, and then follows the
theme and its mode. Setting `titlebar_background` or `titlebar_button_shape`
replaces the theme's title bar skin with drawn bars. A `themes` entry may hold its own `window` and
`window_rules`, whose values lie over the profile's one by one.
`animation_speed` multiplies every duration.

Switching theme or shell regenerates the include: a provider kept across a
profile switch receives the new theme through its ambient context, and one
restarted with other settings writes on its first poll. Outside Hyprland the
provider writes nothing, but its `window` state still follows the theme and
settings, so the Settings page shows the values that will apply.

### Window rules

A rule gives one kind of window, one application or MESH's own surfaces a few
values of their own. Themes write rules in `--window-rules`, shells in
`shell_rules`, you in `window_rules`; they merge property by property in that
order. The vocabulary belongs to `mesh.compositor`, not to Hyprland, so another
compositor's provider can map it.

```css
--window-rules: terminal opacity(0.92 0.86) blur(on), dialog titlebar(off), class(org.gnome.Calculator) float(on);
```

```json
"window_rules": {
  "terminal": { "opacity": 0.9, "opacity_inactive": 0.8 },
  "class:org.gnome.Calculator": { "float": true, "center": true },
  "dialog": { "enabled": false }
}
```

| Selector | Matches |
| -------- | ------- |
| `window` | Every window |
| `floating` | Floating windows |
| `dialog` | Modal dialogs |
| `terminal`, `file-picker`, `auth-prompt` | Known terminals, portal file pickers, polkit and passphrase prompts |
| `picture-in-picture` | Browsers' picture-in-picture windows |
| `class:<application id>` (`class(<id>)` in CSS) | One application |
| `surfaces` | Every MESH surface |
| `surface:<module id>` (`surface(<id>)` in CSS) | One module's surfaces |

| Property | Values | On |
| -------- | ------ | -- |
| `opacity`, `opacity_inactive` | 0.4–1; `opacity(a b)` in CSS sets both | windows |
| `radius`, `border` | pixels | windows |
| `shadow`, `dim`, `titlebar`, `float`, `center` | `on`/`off`, booleans in JSON | windows |
| `blur`, `dim_around` (`dim-around` in CSS) | `on`/`off` | both |
| `animation` | `none`, `fade`, `pop`, `slide`; `genie` for windows | both |
| `enabled` | boolean | both |

Later rows of the selector table win over earlier ones, and an application over
its kind. `float` and `center` act when a window opens. No property hides,
moves or closes a window, and opacity stops at 0.4, so a rule cannot lose one.
At most 64 rules per layer apply. An unknown selector, property or value is
left out and listed in the provider's `rule_errors`; `rules` lists what is in
effect, where it came from and what the compositor cannot apply now, such as
`titlebar` without the plugin.

**Settings → Appearance → Windows → Window rules** has a switch for each rule;
turning one off stores `"enabled": false` in your `window_rules`.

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
| `bind_restore_window` | `CTRL + SUPER + M` | brings the last minimized window to the workspace in view, inside Hyprland; press again for the one before |
| `bind_window_switcher` | empty | `surface toggle switcher` |
| `bind_inspector` | empty | `surface toggle inspector` |

An empty value leaves the action unbound. `extra_binds` adds more:

```json
"@mesh/hyprland-config": {
  "enabled": true,
  "bind_launcher": "SUPER + Space",
  "extra_binds": { "SUPER + O": "surface toggle @mesh/glass-widgets" }
}
```

In the Island shell the aliases open panels of one surface. Panels without an
alias take binds through the module's actions:

```json
"extra_binds": {
  "SUPER + S": "action @mesh/dynamic-island search",
  "SUPER + C": "action @mesh/dynamic-island clock"
}
```

Your entries are added to the composition's; repeating one of its chords
replaces that entry.

Chords may contain only letters, digits, spaces, `+`, `_`, `:`, `-` and `.`;
`mesh-shell` arguments only letters, digits, spaces and `@/#:._-`. Anything
else is dropped. `command` names the `mesh-shell` executable when it is not on
Hyprland's `PATH`.

### Turning it off

Turning `enabled` off writes a stub file and takes back live what MESH set:
its binds, its window rules, the glass and title bars, and every option and
animation, which return to the value they had before MESH changed them. The
same happens to each value a new theme or shell no longer sets. Hyprland cannot
report two things, which return on its next reload: a bind of yours on a chord
MESH took, and the animations of a session that started with the include.

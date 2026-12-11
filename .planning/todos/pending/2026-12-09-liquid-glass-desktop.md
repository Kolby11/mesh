# Liquid Glass desktop look

Backlog: "Restyle the Glass profile after the liquid-glass desktop reference" under *Glass shell follow-ups*.

References (frames of the user's `liquid_glass_desktop.mp4`, an "amorphous glass" desktop) in
`docs/reference/shells/`: `liquid-glass-desktop-widgets.png` (whole desktop),
`liquid-glass-desktop-widgets-detail.png`, `liquid-glass-desktop-bar.png`,
`liquid-glass-desktop-control-center.png`, `liquid-glass-desktop-system-menu.png`.

## The look

Glass is quiet: thin, frosted, tinted by the wallpaper behind it, with a fine light rim and soft
depth. Text is white at high and medium emphasis. Radii are moderate (14–18 px on cards and panels,
pill-shaped controls). There are no heavy gradients or dark slabs.

- **Top bar** (`@mesh/glass-bar`): one full-width strip about 30 px tall at 1080p, frosted and tinted,
  with a thin rim and no separate islands.
  - Left: a small workspace pill (dot plus active dash).
  - Centre: the date and time as plain text.
  - Right: system readouts (temperature, CPU, GPU, memory, each icon plus percent), tray icons, then
    one grouped pill of quick icons (record, Wi-Fi, notifications, volume, power) that opens the
    control center.
  - Hovering a readout highlights its group. A click opens a system menu: rows of icon, label,
    value and chevron (temperature, fan, memory, processor, load, network, storage, graphics),
    with footer icon buttons.
- **Control center** (top right, under the quick-icons pill): a column of glass controls on a
  transparent popup, not a slab.
  - Round 44 px buttons: screenshot and settings on the left, lock and power on the right.
  - A pill volume slider with an icon.
  - Two-column pill tiles: Wi-Fi (round icon, name, network subtitle, chevron that expands a network
    list in place), Bluetooth, power profile (with its mode as subtitle) and Night Light.
  - Active tiles (Dark Style, Do Not Disturb) are near-white with accent-coloured text.
- **Widgets** (`@mesh/glass-widgets`, a left column under the bar, frosted cards):
  - Media: large square artwork, title, artist, the player app's badge, a progress bar with elapsed
    and remaining time, and previous, play/pause and next controls.
  - A compact now-playing card below it.
  - Analog clock: a rounded-square tile with ticks, the numerals 12/3/6/9, and a contrasting second
    hand.
  - Weather: city, large temperature, condition and H/L, an hourly row (time, icon, temperature) and
    daily rows (day, icon, low, a range bar coloured cool→warm, high).
  - Calendar: large day number with month and weekday, a week strip with today circled in the
    accent, and events below.
- **Dock**: already close (compact shelf of app artwork with running dots).

## Progress

Landed 2026-12-10: the liquid-glass material is frosted (blurred pill, card and panel backdrops,
lighter tints, a visible rim, 16 px cards). `@mesh/glass-material` gained the roles the remaining
layout needs (`glass.surface.strip`, `glass.radius.strip`, `glass.surface.menu`, `glass.surface.tile`
and `.active`, `glass.text.tile.active`, `glass.fill.tile.icon` and `.active`,
`glass.text.tile.icon.active`, `glass.radius.tile`, `glass.range.track`/`.fill`,
`glass.clock.tick`/`.hand`/`.second`, `glass.accent.today`, `glass.text.on.today`), and the media,
weather and spectrum cards take their radii from tokens. The bar, control center and widget
column are still to build.

Notes for that work:

- The islands branch of `glass-bar` is the Glass layout; tapedeck and the other compositions use
  the `desktop_layout` variants, and `Status` and `ControlCenter` are shared with them.
- Existing tests rely on these refs: `glassControls`, `glassCalendar`, `musicIsland`, `islandSeek`,
  `glassVolume`, `glassBrightness`, the `elapsed` text and the control center's battery `footer`.
  The widget tests rely on `widgetDesktop`, `mediaFrame`, `weatherFrame`, `resizeToggle` and
  `resizeHandle`, and on the `on{Media,Weather}{Width,Height,Reset}` handlers. Keep those, and update
  the default-size and position assertions on purpose.
- The Material Symbols pack has the needed icons: `sensors-temperature`, `memory`, `computer`,
  `video-display`, `drive-harddisk`, `audio-visualizer`, `media-record`, `notifications(-disabled)`,
  `bluetooth`, `system-suspend`, `system-shutdown`, `go-next` and `go-down`.
- `mesh.tray` 2.0 has a provider (`@mesh/status-notifier-tray`) but no frontend yet; no lock,
  screenshot or night-light contract exists.
- The ignored `theme_preview` tests composite over flat grey and show icons as missing markers.
  A wallpaper preview needs `mesh_core_render::set_backdrop_image` plus a `PaintContext` (see
  `glass/cpu_timing.rs`) and the Material Symbols bindings registered through
  `mesh_core_icon::replace_default_bindings`.
- The live Glass profile overrides `glass.backdrop.*` through its saved strength preset
  (blur 5, liquid 100), so the theme's frosted defaults show only after choosing a frosted
  strength in Settings.

## Data gaps

- `mesh.weather` 1.1 has `daily: Day[]?` (time, low, high, condition). The card hides daily rows
  when it is absent.
- No calendar-events service exists. The calendar card shows the week strip and a "No events" line.
- `mesh.system` 1.5 has temperature, CPU, optional GPU, memory, swap, disk, network rates and
  uptime, but no fan speed or load average. Show only what the contract provides.

## Constraints

Modules stay token-only. Colours and radii come from `@mesh/glass-material` tokens that
`liquid-glass` sets, so tapedeck and the other themes keep their own look through the same modules
(see the theme-conformance backlog item). Settings, Liquid/Glossy strength presets and
reduced-transparency must keep working.

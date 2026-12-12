# Shipped Modules

This index is generated from canonical `module.json` manifests currently under
`modules/`. Directories without a manifest are source fragments or unfinished
modules and are not listed as installable modules.

All shipped defaults are ordinary modules. They receive no hidden privilege
from their `@mesh` scope and may be replaced by compatible third-party modules.

## UI modules

All are `ui` modules. Placement is `surface` when the module declares default
`mesh.surface` placement and `embedded` when other components or profiles mount it.

| Module | Placement | Entrypoint | Purpose |
| --- | --- | --- | --- |
| `@mesh/navigation-bar` | surface | `src/main.mesh` | Top bar with start/center/end `mesh.navigation.item` regions; defaults place the widget modules below |
| `@mesh/workspaces-widget`, `@mesh/window-title-widget`, `@mesh/clock-widget`, `@mesh/brightness-widget`, `@mesh/volume-widget`, `@mesh/theme-widget`, `@mesh/language-widget`, `@mesh/battery-widget`, `@mesh/settings-widget` | embedded | `src/main.mesh` | Independent `mesh.navigation.item` contributions any bar can host; per-instance props come from profile placements |
| `@mesh/media-pill` | embedded | `src/main.mesh` | Compact now-playing pill with play/pause and a live elapsed time, written in TypeScript: the reference for `mesh.use`, method calls and `mesh.every` in JS components; a `mesh.navigation.item` contribution |
| `@mesh/audio-popover` | embedded | `src/main.mesh` | Audio control surface |
| `@mesh/quick-settings` | embedded | `src/main.mesh` | Quick settings surface |
| `@mesh/settings` | surface | `src/main.mesh` | Settings window with toolbar search, four sidebar groups, responsive page cards and an output diagram driven by the display provider; Appearance, Keyboard and Advanced pages, Audio master volume with drag-to-preview and release-to-apply, and data-driven pages with list → detail drill-down (Wi-Fi, Bluetooth, Sound devices, Display, Power, Notifications, Language & Time, Accessibility, Apps, Privacy, Shell Layout, About, Storage, Users) in `components/prefs-page.mesh` |
| `@mesh/debug-inspector` | surface | `src/main.mesh` | Runtime inspection surface |
| `@mesh/composition-editor` | surface | `src/main.mesh` | Replaceable visual editor for author-declared component slots |
| `@mesh/text-selection-proof` | surface | `src/main.mesh` | Text-selection proof surface |
| `@mesh/touch-gesture-proof` | surface | `src/main.mesh` | Touch and gesture proof surface |
| `@mesh/blur-test` | surface | `src/main.mesh` | Isolated `backdrop-filter`/blur debugging surface (disabled by default) |
| `@mesh/opacity-test` | surface | `src/main.mesh` | Opacity control surface without compositor blur (disabled by default) |
| `@mesh/language-popover` | embedded | `src/main.mesh` | Embeddable language chooser |
| `@mesh/theme-selector` | embedded | `src/main.mesh` | Embeddable theme chooser |
| `@mesh/prism-shelf` | surface | `src/main.mesh` | Bottom workspace and status capsule with an app launcher and tiled control center |
| `@mesh/glass-bar` | surface | `src/main.mesh` | Floating panels, menu strip, taskbar or workspace rail. The clock opens one panel with notifications beside the date, month calendar and day cards; also hosts live audio/brightness controls |
| `@mesh/observatory-instruments` | surface | `src/main.mesh` | CPU trace, charge estimate, transfer rates, day/year progress, forecast and interactive lunar almanac |
| `@mesh/glass-widgets` | surface | `src/main.mesh` | Desktop clock, media and weather cards arranged by the composition; each card resizes by edge and corner grips or S/M/L presets and lays its content out for its own size |
| `@mesh/keybind-help` | surface | `src/main.mesh` | Keyboard shortcuts window opened by `F1`, listing every binding by surface |
| `@mesh/cheatsheet` | surface | `src/main.mesh` | Dark compositor-shortcut cheatsheet: the window manager's described keybinds in sections and columns of keycaps; reads `mesh.wm-keybinds`; open it with `mesh-shell` IPC `shell:toggle_surface:@mesh/cheatsheet` |
| `@mesh/radial-launcher` | surface | `src/main.mesh` | Radial overlay with a retained app ring, a clock hub and media wedges |
| `@mesh/drawing-canvas` | embedded | `src/main.mesh` | Retained drawing commands with path-shaped interactive regions |
| `@mesh/glass-power` | surface | `src/main.mesh` | Hidden right-edge power panel: hovering the middle of the edge slides out sleep, restart and power off; restart and power off need a second click |
| `@mesh/halo-orb` | surface | `src/main.mesh` | Always-visible orb that toggles the radial launcher, with the shell switcher beside it |
| `@mesh/glass-dock` | surface | `src/main.mesh` | Glass shelf of app icons with running dots and the launchers after a separator, neighboring-icon magnification, compact shelf or vertical application rail |
| `@mesh/app-launcher` | embedded | `src/main.mesh` | Searchable grid and list launcher. Enter in search opens the first match. Shift+Tab reaches Grid then List. Tab or Down enters results, arrows navigate, and Enter opens the focused app. Escape returns to the launcher button. The host chooses which side of its trigger it opens on |
| `@mesh/level-osd` | surface | `src/main.mesh` | Brief volume and brightness indicator driven by live service changes |
| `@mesh/zenith-frame` | surface | `src/main.mesh` | Screen frame with rounded inner corners. The default instance paints it on the bottom layer; `edge` instances (`top`, `right`, `bottom`) reserve those strips so windows sit inside. Hovering the middle of the top strip opens the Zenith dashboard |
| `@mesh/zenith-bar` | surface | `src/main.mesh` | Vertical bar forming the frame's left edge: launcher, workspace dots with a travelling active pill, the active window title read top to bottom, a stacked clock that toggles the dashboard, network, Bluetooth and battery status, the shell switcher and a power button that toggles the session drawer |
| `@mesh/zenith-dashboard` | surface | `src/main.mesh` | Drawer from the top frame edge with Dashboard (greeting and uptime, weather, clock, month calendar, load meters, current track), Media and Performance tabs. The path from the top-edge activation point to the drawer stays open during pointer travel. Leaving starts a 400 ms grace period. Escape and the close button dismiss it immediately |
| `@mesh/zenith-session` | surface | `src/main.mesh` | Drawer from the right frame edge with large suspend, restart and power-off buttons; Escape or an outside click closes it |
| `@mesh/zenith-osd` | surface | `src/main.mesh` | Drawer from the right frame edge with vertical volume and brightness bars, shown briefly when either level changes |
| `@mesh/glass-notifications` | surface | `src/main.mesh` | Glass notification toasts that drop from the top centre under the bar, newest on top; plays the enabled notification cue for new popups and honors silent notifications |
| `@mesh/glass-dashboard` | surface | `src/main.mesh` | Overlay with system meters and history, the current track with a live spectrum, notifications and weather |
| `@mesh/glass-wallpapers` | surface | `src/main.mesh` | Overlay wallpaper picker: tilted carousel and colour strip; applies through `mesh.theme.set_backdrop_image`; not in the glass composition |
| `@mesh/wallpaper-carousel` | surface | `src/main.mesh` | Wallpaper selector widget under the bar: endless strip of tall cards that slide, shrink with distance and pan across `mesh.wallpapers` panoramas |
| `@mesh/wallpaper-parallax` | surface | `src/main.mesh` | Wallpaper picker under the bar: endless strip of five slanted cards that slide while their upright `mesh.wallpapers` panoramas pan in parallax; the glass composition's wallpaper selector |
| `@mesh/profile-switcher` | embedded | `src/main.mesh` | Shell switcher trigger; also a `mesh.navigation.item` contribution |
| `@mesh/profile-menu` | embedded | `src/main.mesh` | Popover listing profiles. In searchable lists, Ctrl+F from a profile row returns to the filter. **Clear search** restores the full list and focuses the filter. Selecting a profile switches live via `mesh.packages` |

The Shell switcher lists the installed profiles. When more than six are installed, search by parts of a name in any order or scroll to browse. Enter selects an exact profile ID, a unique exact display name, or the sole remaining result. With several matches, press Down to focus the first result or Up to focus the last. Use the arrow keys to browse, then press Enter to switch. The profiles below include their own compositions and theme defaults.

| Profile | Desktop |
| --- | --- |
| `nocturne`, `liquid-glass` | Floating top panel, date and weather clock, media card and centered application shelf |
| `paper` | Thin menu strip, numbered workspaces, large desktop clock and compact application shelf |
| `tapedeck` | Bevelled taskbar with running application buttons, LCD-style clock and bottom application shelf |
| `gruvbox-folio` | Ledger’s desk journal in cream and olive, with a charcoal dark mode. Switch modes under Settings → Appearance. Inspired by an OpenBox desktop that switches both its terminal and launcher palettes. [Showcase video](https://www.reddit.com/r/unixporn/comments/9y8yck/) |
| `ledger` | A desk folio with an inbox digest and a focus timer with 5-, 25- and 50-minute presets. It remembers the selected length, starting at 25 minutes by default. The timer resumes after a profile switch. If it expires while Ledger is closed, it shows 00:00 on return and skips the completion sound. Choose **Dark** in Settings → Appearance for charcoal pages and parchment lettering. The margin note restores unfinished edits after a clean profile switch. Press Enter to save or choose Discard to restore the saved text. [Showcase](https://www.reddit.com/r/unixporn/comments/1qw1cpe/hyprland_eink_inspired_rice/) |
| `pocket` | A four-tone handheld panel with a Lights Out puzzle, tally counter and cartridge-style application picker. The board and displayed hint survive a clean profile switch. **Hint** marks a tile to press. **Restart** restores the starting board, and playing again after a win deals a different puzzle. The tally survives a clean profile switch. **Undo reset** restores the previous count until you start counting again. [Showcase](https://www.reddit.com/r/unixporn/comments/1clgus8) |
| `cyanotype` | Draftboard’s measurement tools and contrast proof on a Prussian-blue print with pale cyan lettering, monospaced figures and fine ruled buttons. Choose **Light** in Settings → Appearance for a pale paper proof with dark blue ink. |
| `draftboard` | A drafting sheet with a scale ruler, aspect fitter, baseline grid, print trim, pitch gauge and a whole-pixel column calculator. **Asset sizing** converts a logical width and height to raster pixels at 100–300% display scales, rounding each dimension up. Enter a width or height in the aspect fitter to calculate the other dimension. In Settings → Appearance, choose **High contrast** for brighter markings and outlined controls. **Contrast proof** previews two hex colors and checks AA contrast for normal and large text. [Showcase](https://www.reddit.com/r/unixporn/comments/1x8g9kk/draftpaper_my_own_wayland_compositor_the_desktop/) |
| `graphite` | Spool’s media rack in grayscale with a soft gray ground, dark ink, square keycaps and instant control transitions. [Showcase](https://www.reddit.com/r/unixporn/comments/1ivfd53/rectangle_i_really_really_like_eink/) |
| `spool` | A rack player with previous, play/pause and next keys, a spectrum display, track-specific cue memory, live playback time, ten-second jog controls, quarter-track seek pads and a tap-tempo pad. Liner notes show the cover supplied by the player. Select the track title, artist or album to copy it. Choose **Mark** to save a cue and **Return** to seek back. The × beside the saved time clears it while playback continues. Click the playback clock to toggle elapsed and remaining time. The clock and cue markers show hours once a reading reaches an hour. Streams with unknown duration show elapsed time. Tap twice for a BPM reading. Reset starts a fresh measurement, as does the first tap after a pause of more than three seconds. [Showcase](https://www.reddit.com/r/unixporn/comments/1phv5wy/xfce_arch_user_tries_to_use_media_player_does_it/) |
| `meridian` | The application ribbon scrolls between the clock and Settings. The workspace bank scrolls independently above playback and energy controls. [PADD showcase](https://www.reddit.com/r/unixporn/comments/1xuq0k0/gnome_a_touch_friendly_lcars_theme_padd/) |
| `workbench` | A beveled workstation drawer with a machine plate, processor inventory, selectable graphics adapter names, available memory and percentage of total RAM in use, disk reserve and swap meter. The processor board shows the mean clock reported by sampled logical CPUs and the hardware maximum when available. The swap meter prefers live system readings and falls back to hardware inventory for older providers. The root volume shows space available to applications in GiB or as a percentage of total capacity. With older providers it labels unallocated space separately. [Showcase](https://www.reddit.com/r/unixporn/comments/elq89w) |
| `kiln` | An ochre weather station with a daylight clock, wind scale, heat reading, humidity dial, peak UV and an hourly forecast browser. The daylight clock shows each reported sunrise and sunset in your desktop time zone. **Refresh weather** requests a new observation, and the last successful update time stays visible even when hourly forecasts are unavailable. [Showcase](https://www.reddit.com/r/unixporn/comments/1hclwwb) |
| `amber-crt` | Phosphor’s conversion tools in amber on dark brown, with solid selection highlights and instant transitions. Inspired by an Amdek Video 310A terminal palette. [Showcase](https://www.reddit.com/r/unixporn/comments/10xt902/) |
| `phosphor` | A violet terminal console for number bases, Unix timestamps, hex colors and Unix permissions. The color decoder expands short RGB and RGBA codes and previews transparency over two contrasting surfaces. It shows the contrast ratio of the entered text color against black and white, accounting for opacity. Choose **Seconds** or **Milliseconds** to read a timestamp in UTC. **Now** fills in the current time in the selected unit. The radix viewer accepts signed decimal, hex (`0x`), octal (`0o`) and binary (`0b`) integers and shows exact results in all four bases. The permission editor converts between octal and symbolic modes. Paste a permission string such as `drwxr-xr-x` to see its octal value, then toggle bits to edit it. **URL component** encodes or decodes an individual URL path segment or query value. It preserves literal plus signs during decoding. Its Unicode reader steps through pasted text one code point at a time and shows the corresponding UTF-8 bytes. Drag across a result and press Ctrl+C to copy it. [Showcase](https://www.reddit.com/r/unixporn/comments/1dw5r4q) |
| `sorbet` | A pastel break station with a breathing pacer, stretch prompts, a water log, an elapsed timer and a desk reset checklist. The water log keeps today and the previous six local dates. Use its arrows to review earlier counts. The stopwatch keeps counting across a profile switch, and a paused time stays paused. **Lap** shows the duration since the previous lap and remembers it until reset. Checklist marks also survive a clean switch. Complete all three tasks to reveal **Start fresh**. [Showcase](https://www.reddit.com/r/unixporn/comments/mioauy) |
| `switchyard` | A network status board with a route inspector, channel occupancy, saved connections and an IPv4 subnet calculator. Enter a CIDR or choose **Use active IPv4 prefix** to see the network block, mask, last address and total address count. [Showcase](https://www.reddit.com/r/unixporn/comments/1xyw0ia/hyprland_cyklercaelestia_v040_a_graphical/) |
| `observatory` | Indigo telemetry cards on a dusk gradient with a bottom launcher shelf. The incoming and outgoing charts share a scale and show their respective peaks across the last 30 transfer samples. Pause holds both charts and peak readings while the current rates keep updating. Use the arrows while paused to inspect each pair of rates and its time before the end of the capture. Resume returns to the latest history. Click the unit in Network transfer to switch between binary byte rates and decimal bit rates. The power card labels time to full charge or remaining runtime and hides its meter when no battery is available. The daily forecast names its location, shows a dash for individual missing readings and displays **Unavailable** when the weather service is offline. The instrument grid draws on the [cykler-caelestia showcase](https://www.reddit.com/r/unixporn/comments/1xyw0ia/hyprland_cyklercaelestia_v040_a_graphical/). |
| `bubblegum` | Left sidebar with workspaces, running apps and system controls, weather and media cards |
| `zenith` | A thin frame around the screen with rounded inner corners and a vertical bar as its left edge. Drawers slide out of the frame: the dashboard from the top (hover the middle of the top edge or click the bar clock), the session menu from the right (the bar's power button) and volume and brightness levels on change. Material 3 tonal palette with dark and light modes. Inspired by the [Caelestia](https://github.com/caelestia-dots/shell) Quickshell shell. |

Draftboard, Kiln, Ledger, Phosphor, Pocket, Sorbet, Spool, Switchyard
and Workbench scroll within the panel when their controls exceed the
available height.

Each bundled profile starts with its matching theme selected in profile
settings. Appearance can change the theme for that profile. The underlying
composition recommends the matching theme when used by a custom profile.

The glass composition follows the liquid-glass showcase's floating islands,
light rims, refracted translucent cards and raised dock lenses. The clock opens
a month calendar; the rightmost status button opens quick
controls. The bell opens the notification center with Do not disturb, clear,
dismiss and notification actions. Search matches words across the app name, title and body. **Clear search** restores the full list. The dock's search button opens the application
launcher. The bar's
dashboard and wallpaper buttons toggle those overlays. The dashboard closes with
Escape, its close button or a click outside the panel. The wallpaper carousel
is a widget under the bar, centred horizontally, driven by arrows,
PageUp/PageDown and the wheel; Enter, Space or a click on the centre card
applies the wallpaper and closes it, and Escape closes it. Notification toasts
anchor to the top edge and slide down from under the bar.
The media card grows a
spectrum strip while audio plays. Desktop media and weather cards expose a size
button that toggles resize mode: drag the bottom-right handle or focus it and
use arrow keys (10 px, Shift for 1 px); Enter/Escape finishes, and Reset restores
responsive defaults. Explicit component size inputs keep the painted card, its
layout wrapper and the spectrum width synchronized. Custom dimensions
persist per component instance and remain bounded by the output; the spectrum
follows the media card width. Desktop widgets use the bottom layer, so wallpaper
clients must use the background layer to stay behind them. Their frost uses the
actual compositor backdrop rather than the configured wallpaper image. Media
controls follow service playback state, progress advances while playing, and
track changes swipe in the requested skip direction. Seeking previews the pointer
position locally, commits once on release, and holds the preview until a matching
playback sample arrives (with a bounded timeout); keyboard seeks commit immediately. Dashboard system meters and CPU history bars
keep fixed layout boxes and animate their bottom-anchored vertical scale, so
fill motion does not require layout on each frame. The dashboard's 24 spectrum
bars also keep fixed 44 px boxes and apply bottom-anchored scale directly from
audio samples, retaining the 4 px minimum without queued height transitions. Popups
support keyboard opening, Escape and outside dismissal through core disclosure.
Control labels are available in English and Slovak. Audio and brightness use
capability-gated providers; unavailable controls stay disabled. The full Settings
surface shares the same material family, including translucent panels, rims and
hover states, while preserving the active theme's colors.

Desktop cards use the configurable `top_offset` prop (360px by default), compact
widths and a stacked layout at 960px or below. The dock reserves space above the
shelf for its selected and neighboring lenses to rise. Motion uses theme timing
and easing, with separate entrance animations for islands, cards and popups.

The Advanced Settings page correlates optimistic prop, provider and module
edits with their individual service calls. Completed or failed calls release
local overrides; stale completions cannot replace newer edits. Changing profiles
clears pending display state, and failures show a localized notice.

## Service providers

| Module | Kind | Entrypoint | Interface/integration |
| --- | --- | --- | --- |
| `@mesh/pipewire-sounds` | backend | `src/main.luau` | Opt-in named freedesktop event cues through PipeWire. The provider checks the user data directory before system directories for freedesktop stereo cues. Within each directory it honors a `.disabled` file first, then tries `.oga`, `.ogg` and `.wav`. Audio Settings controls enablement and volume, with individual previews for installed confirmation, volume and notification sounds. Notification sounds can be muted independently while confirmations and volume changes remain audible. Rapid volume adjustments share a cue, and a distinct event can sound while it plays. |
| `@mesh/pipewire-audio` | backend | `src/main.luau` | `mesh.audio` through native PipeWire events and control tools |
| `@mesh/pulseaudio-audio` | backend | `src/main.luau` | `mesh.audio` through PulseAudio tools |
| `@mesh/backlight-brightness` | backend | `src/main.luau` | `mesh.brightness` through `brightnessctl`; level changes arrive through a `fs.watch` of the backlight's `actual_brightness` |
| `@mesh/upower-power` | backend | `src/main.luau` | Power state through UPower tooling |
| `@mesh/hyprland-wm` | backend | `src/main.luau` | Hyprland shell/window-manager integration |
| `@mesh/device-info` | backend | `src/main.luau` | Linux device information for system/settings surfaces |
| `@mesh/mpris-media` | backend | `src/main.luau` | `mesh.media` through `playerctl`, with per-instance playback controls, cached cover art and fallback to a remaining player when the selected player closes |
| `@mesh/open-meteo-weather` | backend | `src/main.luau` | `mesh.weather` from Open-Meteo, located by settings or IP. Current observations require both measured and apparent temperatures. Incomplete responses leave the last successful observation and its timestamp intact. Hourly points require a reported temperature and timestamp. Publishes `mesh.weather` 1.1 `daily` rows for the next seven local days; a day without both extremes is left out. |
| `@mesh/networkmanager-network` | backend | `src/main.luau` | `mesh.network` through `nmcli` |
| `@mesh/hyprland-apps` | backend | `src/main.luau` | `mesh.apps`: desktop entries joined with Hyprland clients, including pinned status in the installed app list. Activation uses the latest accepted window list. A failed window query keeps the published list and retries after 1 s; three consecutive failures report Hyprland unavailable |
| `@mesh/wf-recorder` | backend | `src/main.luau` | `mesh.recorder` through `wf-recorder`. Each attempt reserves a unique `Recordings/recording-XXXXXXXX/` folder in the videos directory and writes `recording.mp4` there. |
| `@mesh/systemd-session` | backend | `src/main.luau` | `mesh.session` suspend, power off and reboot through `systemctl` |
| `@mesh/status-notifier-tray` | backend | `src/main.luau` | `mesh.tray`: StatusNotifier watcher/host, item state and controls |
| `@mesh/freedesktop-notifications` | backend | `src/main.luau` | `mesh.notifications`: owns `org.freedesktop.Notifications` through `mesh.dbus_serve`. The Glass notification center can pause ordinary popups for 15 minutes or one hour and shows the local resume time. The 1.2 `PopupShown` event identifies a new popup and whether it should be silent. Replacing an existing notification updates it in place. |
| `@mesh/proc-system` | backend | `src/main.luau` | `mesh.system` 1.5 from `/proc`, hwmon, DRM sysfs and `df`, including swap capacity and usage, and root filesystem space available to unprivileged applications. Graphics readings come from the busiest adapter whose driver reports `gpu_busy_percent` (amdgpu); runtime-suspended adapters are not read, and the fields are absent on other drivers. Transfer rates sum changes on non-loopback interfaces present in consecutive samples |
| `@mesh/cava-visualizer` | backend | `src/main.luau` | `mesh.visualizer` spectrum bars from `cava` |
| `@mesh/wallpaper-directory` | backend | `src/main.luau` | `mesh.wallpapers` lists Prism Ribbon first when bundled, followed by images in the configured folder. Settings → Appearance shows six choices at a time with **Show more**. The ribbon remains available without the folder. ImageMagick produces thumbnails and 16:9 panoramas. Transient listing failures keep the last list and retry after 5 s. Refresh and polling detect source edits, keep the last successful previews while replacements load, and retry failed conversions |
| `@mesh/hyprland-keybinds` | backend | `mesh.wm-keybinds` provider: described `hl.bind` calls from the Hyprland Lua config, grouped by `--##! Section` comments |

MPRIS follows metadata and playback status, resamples position every two seconds
for external seeks, and downloads artwork separately from playback updates.
Queries and controls target the player selected by the metadata stream; if it
exits, sampling falls back to an available player.
Playback position stays provider-owned after a seek. The desktop slider previews
its drag locally, then reconciles with playback; the seek command does not pin
the shared position to its requested value, because playback may already have
advanced when the next sample arrives.
Queued metadata and cava frames publish the newest sample from each batch;
cava levels are rounded to hundredths, and a frame equal to the last one is not
published, so near-silent streams do not redraw consumers;
stale artwork requests are cancelled when the track's art URL changes.

## Interfaces and resource packs

| Module | Kind | Contribution |
| --- | --- | --- |
| `@mesh/audio-interface` | interface | `mesh.audio` contract |
| `@mesh/wm-interface` | interface | Compositor-neutral `mesh.wm` workspace/window contract |
| `@mesh/power-interface` | interface | `mesh.power` battery contract |
| `@mesh/brightness-interface` | interface | `mesh.brightness` backlight contract |
| `@mesh/device-interface` | interface | Base device-information interface for settings/system surfaces |
| `@mesh/media-interface` | interface | `mesh.media` now-playing contract |
| `@mesh/weather-interface` | interface | `mesh.weather` conditions and hourly forecast, with optional daily high/low, sunrise, sunset, peak UV, current humidity and wind, and (1.1) a multi-day `daily` forecast |
| `@mesh/network-interface` | interface | `mesh.network` connectivity and Wi-Fi contract |
| `@mesh/apps-interface` | interface | `mesh.apps` pinned, running and installed application contract |
| `@mesh/tray-interface` | interface | `mesh.tray` item state and activation contract |
| `@mesh/notifications-interface` | interface | `mesh.notifications` desktop notification contract |
| `@mesh/system-interface` | interface | `mesh.system` processor, graphics adapter (1.5), memory, disk, temperature and network load |
| `@mesh/visualizer-interface` | interface | `mesh.visualizer` audio spectrum contract |
| `@mesh/wallpapers-interface` | interface | `mesh.wallpapers` wallpaper library contract |
| `@mesh/wm-keybinds-interface` | interface | `mesh.wm-keybinds` compositor keybind contract: sections of described binds |
| `@mesh/recorder-interface` | interface | `mesh.recorder` screen-recording contract |
| `@mesh/session-interface` | interface | `mesh.session` suspend, power-off and reboot contract |
| `@mesh/liquid-glass` | theme | Quiet frosted glass tinted by the wallpaper, a fine light rim, a shallow `circle` bezel, 16 px cards, white text and blue accents. Tunes `@mesh/glass-material`. |
| `@mesh/glossy-glass` | theme | Glossy glass: blurred, bubble-like translucent pills with a narrow `squircle` lens edge, neutral tints and blue accents. Tunes `@mesh/glass-material`. |
| `@mesh/frutiger-aero` | theme | Frutiger Aero palette: frosted-white glass, sky and aqua blues, grass-green accents, Noto Sans; light (default) and dark modes; tunes `@mesh/glass-material` |
| `@mesh/vitrum` | theme | Vitrum palette, after the niri glass shell: lit-from-within glass tinted by a violet accent with a mint second hue, rounded parts, Inter; dark (default) and light modes; tunes `@mesh/glass-material` |
| `@mesh/prism` | theme | Graphite surfaces, pearl text, blue accents and a bundled spectral ribbon wallpaper |
| `@mesh/nocturne` | theme | Nocturne palette on Material surfaces: deep violet tonal surfaces, mint second hue, orange tertiary, generous rounding, Inter; dark only |
| `@mesh/paper` | theme | Paper palette on Material surfaces: warm cream, ink text, deep green accent, hairline borders, Fraunces brand face; light only |
| `@mesh/tapedeck` | theme | Tapedeck palette: grey chrome, navy accent, square corners, black outlines, hard offset shadows and a bevel on glass pills; IBM Plex Mono; light only |
| `@mesh/bubblegum` | theme | Light theme with pastel pink and lavender fills, raspberry, violet and teal accents, plum outlines, hard offset shadows, large radii, Fredoka and Nunito |
| `@mesh/zenith` | theme | Zenith palette, after the Caelestia Quickshell shell: Material 3 tonal surfaces from a periwinkle seed with an orchid third hue, Rubik, 12–25 px rounding, springy drawer motion; dark (default) and light modes; tunes `@mesh/glass-material` to solid surfaces |
| `@mesh/display-interface`, `@mesh/input-interface`, `@mesh/power-profile-interface`, `@mesh/time-interface`, `@mesh/bluetooth-interface`, `@mesh/idle-interface` | interface | `module.json` | `mesh.display` (outputs, scale, HDR, adaptive sync, night light), `mesh.input` (pointer, touchpad, cursor), `mesh.power-profile`, `mesh.time` (time zone, NTP), `mesh.bluetooth`, `mesh.idle` (idle timers, lock policy) |
| `@mesh/hyprland-display`, `@mesh/hyprland-input` | backend | `src/main.luau` | Hyprland providers over `hyprctl eval` and `hyprsunset`; input options are read from Hyprland's request socket (`getoption` through `hyprctl` only without it); changes are runtime-only, so the last values persist in `self.storage` and are re-applied at start |
| `@mesh/power-profiles-daemon`, `@mesh/timedatectl-time`, `@mesh/bluetoothctl-bluetooth` | backend | `src/main.luau` | power-profiles-daemon properties over D-Bus, `timedatectl` and BlueZ `bluetoothctl` providers; power profiles and Bluetooth refresh on D-Bus signals |
| `@mesh/hypridle-idle` | backend | `src/main.luau` | Runs a MESH-owned hypridle while "Let MESH manage idle" is on. If a timer changes during a config write, the daemon starts with the latest settings. Turn off any other hypridle first |
| `@mesh/network-details-interface`, `@mesh/hardware-interface`, `@mesh/audio-devices-interface` | interface | `module.json` | `mesh.network-details` (connection details, scan results, saved networks, VPN, hotspot), `mesh.hardware` (model, processor, memory, graphics, disks), `mesh.audio-devices` (outputs, inputs and per-application streams) |
| `@mesh/nmcli-network-details`, `@mesh/sysfs-hardware`, `@mesh/wpctl-audio-devices` | backend | `src/main.luau` | Network details reads NetworkManager’s cached access points over D-Bus (falling back to `nmcli`) and requests a Wi-Fi scan on explicit refresh; access-point strength, last-scan and bitrate changes re-read only the scan list. Hardware reads `/sys`, `/proc`, `df` and `lspci`. Audio devices uses `wpctl` |
| `@mesh/volume-presentation` | library | Luau `require("@mesh/volume-presentation/volume")`: level normalization, scroll steps and the semantic volume icon shared by every audio frontend |
| `@mesh/drawing` | library | Luau path helpers and drawing command validation for `@mesh/drawing-canvas` |
| `@mesh/glass-material` | library | Shared surface gradients, translucent fills, text, accents, rims, hovers, shadows and `--glass-backdrop-{pill,card,dock,panel,flare,lens}` blur/refraction materials, plus strip, menu, tile, range-bar, clock-hand and today-accent roles; defaults derive from any theme, with Liquid Glass and Frutiger Aero tuning them |
| `@mesh/shell-ui-interface` | interface | Named UI extension-point contracts a host surface renders foreign module UI into |
| `@mesh/icons-default` | icon-pack | Default semantic icon mappings |
| `@mesh/icons-material-symbols` | icon-pack | Material Symbols font and codepoint mappings |

## Compositions

A composition module (`mesh.kind: "composition"`) binds root component
instances, surface placement, and provider selection into one named, active
desktop layout. See [module-system §5](../spec/01-module-system.md).

| Module | Kind | Contribution |
| --- | --- | --- |
| `@mesh/prism-desktop` | composition | Prism shelf, wallpaper and Settings. Activate with `mesh-shell profile use prism`. Click the shelf clock for media, connectivity, display, sound and session controls. |
| `@mesh/halo` | composition | A bare desktop with one orb that opens the radial launcher |
| `@mesh/glass` | composition | Liquid-glass desktop: glass bar, desktop cards, dock, notification toasts, dashboard and wallpaper carousel; recommends the liquid glass theme |
| `@mesh/zenith-desktop` | composition | Zenith frame, left bar, top dashboard drawer, right session and level drawers, notification toasts, wallpaper and Settings; recommends the Zenith theme. Activate with `mesh-shell profile use zenith`. |
| `@mesh/desk` | composition | The default desktop: a top navigation bar and a settings window, bound to the PipeWire and backlight providers |

## Module anatomy

An installable module contains one canonical manifest. A UI module exports one
primary/default public component, can declare additional public contributions,
and can keep internal components private. Data-only modules need no script or
component entry. A typical executable module looks like:

```text
module-name/
├── module.json
├── src/
│   └── main.mesh or main.luau
├── config/            optional catalogs/settings data
└── assets/            optional module-owned assets
```

UI modules use `.mesh`; backend providers use Luau;
interfaces are declarative data; and resource packs map semantic names to
assets. A `ui` module's optional `mesh.surface` sets its default placement and
whether direct install mounts it; profiles can mount any `ui` module. See the [platform philosophy](../spec/00-philosophy.md) and
[module-system specification](../spec/01-module-system.md).

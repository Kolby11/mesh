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
| `@mesh/navigation-bar` | surface | `src/main.mesh` | Top bar with start/center/end `mesh.navigation.item` regions; defaults place the widget modules below. It is `on_demand`, so Tab works only after a click or `mesh-shell focus @mesh/navigation-bar` ([10 §3](../spec/10-keyboard.md)); the clock is a non-interactive label, not a Tab stop |
| `@mesh/workspaces-widget`, `@mesh/window-title-widget`, `@mesh/clock-widget`, `@mesh/brightness-widget`, `@mesh/volume-widget`, `@mesh/dnd-widget`, `@mesh/theme-widget`, `@mesh/language-widget`, `@mesh/battery-widget`, `@mesh/settings-widget` | embedded | `src/main.mesh` | Independent `mesh.navigation.item` contributions any bar can host; per-instance props come from profile placements. `@mesh/dnd-widget` toggles do-not-disturb, or with `panel` opens the notification list with a do-not-disturb switch and clear-all |
| `@mesh/media-pill` | embedded | `src/main.mesh` | Compact now-playing pill with play/pause and a live elapsed time, written in TypeScript: the reference for `mesh.use`, method calls and `mesh.every` in JS components; a `mesh.navigation.item` contribution |
| `@mesh/audio-popover` | embedded | `src/main.mesh` | Audio control surface: the output level, and `@mesh/volume-mixer` behind a disclosure button |
| `@mesh/focus-timer` | embedded | `src/main.mesh` | Focus timer for any bar: a control that opens a dial with focus rounds, short breaks and a long break. Props set the lengths, the rounds, `auto_start`, `silence` (do not disturb while focusing; a mute the user made is left alone) and the panel colours. A running session is stored by its end time, so it survives reloads; the closed control wakes once a minute. `@mesh/focus-timer/session` has the rules |
| `@mesh/load-runner` | embedded | `src/main.mesh` | A small cat for any bar that sleeps while the processor is quiet and runs faster as load rises. Props set its colours, height and an optional percentage. It draws nothing new while asleep; moving costs a few percent of a core, so no shipped bar hosts it. `@mesh/load-runner/pace` has the thresholds |
| `@mesh/volume-mixer` | embedded | `src/main.mesh` | Volume and mute per playing application, plus the output device choice; streams of one application share a row. Props `show_outputs` and `max_level` (up to 150). Colour props `accent`, `ink`, `quiet_ink` and `fill` take the host's own tokens. A host lists it in `uses.modules` and embeds `<VolumeMixer />`; the mixer reads `mesh.audio-devices` under its own grants, so the host needs no audio-devices capability. Its data and actions come from `@mesh/audio/mixer`, which any shell can use directly |
| `@mesh/quick-settings` | embedded | `src/main.mesh` | Quick settings surface |
| `@mesh/settings` | surface | `src/main.mesh` | Settings window with toolbar search and four sidebar groups. Hosts can import `@mesh/settings/panel` with `embedded={true}` to supply their own navigation and call `previousPage()` through `bind:this`. Every page uses the grouped-list kit in `components/kit/` (page head with breadcrumb, hero, groups, rows, chips, empty states; themes tune it through `--glass-settings-group-*` and `--glass-settings-hero-*`); continuous values (brightness, colour temperature, scale, pointer speed, text size, volumes, banner duration, idle timers) are sliders that preview while dragging and write on release or a key step. Data-driven pages with list → detail drill-down (Wi-Fi, Bluetooth, Sound devices, Display, Power, Notifications, Language & Time, Accessibility, Apps, Privacy, Desktop presets, About, Storage, Users) live in `components/prefs-page.mesh`; Appearance, Keyboard, Modules, Diagnostics, Default apps (`components/default-apps-page.mesh`) and Startup apps (`components/startup-page.mesh`) have their own components. Default apps lists the `mesh.default-apps` categories (browser, mail, file manager, terminal, images, video, audio, text) with each one's installed handlers as a radio group and calls `set_default`; Startup apps lists `mesh.autostart` entries with a switch each and Remove for the user's own, and adds an installed app found by name in `mesh.apps`. Both ask their provider to re-read when opened. Display adds an editable output arrangement (`components/display-arrangement.mesh`, geometry in `lib/arrange.luau`) with drag, arrow-key and button moves that snap monitors edge to edge and apply through `mesh.display.set_layout`, numbered monitor tiles and an Identify button that briefly shows `@mesh/monitor-identify`, a primary-display choice that writes `shell.outputs.primary`, and a choice of four rotations with or without horizontal reflection for the selected monitor that calls `mesh.display.set_transform` and reverts the whole previous layout after 15 s unless kept; a Display profiles group (`components/display-profiles.mesh`) saves, lists, applies, renames and deletes named configurations with an apply-automatically switch, asking to keep a profile that changes resolution, scale or orientation. Sound opens with an output hero and master volume; Power with a battery hero; Desktop presets shows profiles as preview tiles. Diagnostics lists `mesh.diagnostics` issues with severity, module, summary, expandable detail and source path, dismisses them, and opens itself on a `reveal` request |
| `@mesh/debug-inspector` | surface | `src/main.mesh` | Runtime inspection surface |
| `@mesh/composition-editor` | surface | `src/main.mesh` | Replaceable visual editor for author-declared component slots |
| `@mesh/text-selection-proof` | surface | `src/main.mesh` | Text-selection proof surface |
| `@mesh/touch-gesture-proof` | surface | `src/main.mesh` | Touch and gesture proof surface |
| `@mesh/blur-test` | surface | `src/main.mesh` | Isolated `backdrop-filter`/blur debugging surface (disabled by default) |
| `@mesh/opacity-test` | surface | `src/main.mesh` | Opacity control surface without compositor blur (disabled by default) |
| `@mesh/language-popover` | embedded | `src/main.mesh` | Embeddable language chooser |
| `@mesh/theme-selector` | embedded | `src/main.mesh` | Embeddable theme chooser |
| `@mesh/prism-shelf` | surface | `src/main.mesh` | Bottom workspace and status capsule with an app launcher and tiled control center |
| `@mesh/glass-bar` | surface | `src/main.mesh` | Floating panels, menu strip, taskbar or workspace rail. The Glass islands layout centers a single time and date button between media and weather. The right side shows up to three tray icons, prioritizing active items, and a menu for all registered items. Right-click an icon or use the three-dot button in the list for app actions. The tray hides when empty. Quick Settings includes Caffeine, notifications, volume and brightness. Clicking the clock opens the calendar and notifications. |
| `@mesh/observatory-instruments` | surface | `src/main.mesh` | CPU trace, charge estimate, transfer rates, day/year progress, forecast and interactive lunar almanac |
| `@mesh/atlas-bar` | surface | `src/main.mesh` | Shared workspace, media and profile controls. Hover Drift to expand the player. Use Change layout on Eidos to cycle between notch, island and bar. |
| `@mesh/atlas-desktop` | surface | `src/main.mesh` | Bottom-layer instruments, app shortcuts and artwork. The composition sets the `variant` prop. |
| `@mesh/glass-selector` | surface | `src/main.mesh` | Scrollable shell picker. Tab into the list, move with Up, Down, Home or End, and press Enter to apply. |
| `@mesh/compact-bar` | surface | `src/main.mesh` | Top bar with a central dashboard trigger. The `variant` prop selects Minimal’s recording indicator, Lickintosh’s notch or Forest’s media and status islands. |
| `@mesh/compact-controls` | surface | `src/main.mesh` | Control Center. The active theme supplies colors through `--dial-*`, `--tile-*` and `--console-*`. Match the bar’s `variant` with `minimal`, `lickintosh` or `forest`. Click the center of the bar to open it and Escape to dismiss. Lickintosh slides the controls down from below the top bar and back up on dismissal. |
| `@mesh/power-flyout` | embedded | `src/main.mesh` | Brightness, power profiles and battery statistics. Anchor to a button with `ref="power"`. |
| `@mesh/lickintosh-widgets` | surface | `src/main.mesh` | Fixed weather forecast and current month calendar on the bottom layer. |
| `@mesh/bubblegum-cards` | surface | `src/main.mesh` | Bubblegum desktop cards on the right edge of the bottom layer: a browsable month with the week number, dots on days that hold `mesh.calendar` events and the next three events, and a `mesh.tasks` to-do list. Tick a task to finish it, click its name to rename it, click the due chip to step through today, tomorrow, next week and none, × to remove it. Prop `top_offset` |
| `@mesh/vector-desktop` | surface | `src/main.mesh` | Fixed bottom-layer desktop. Fits the three Vector components into the work area above the dock. |
| `@mesh/vector-picker` | embedded | `src/main.mesh` | Seven app buttons expand on hover or keyboard focus. The angled panel draws the keyboard focus border. String props `files`, `terminal`, `browser`, `chat`, `games`, `library` and `music` select preferred desktop IDs without the .desktop suffix. Missing choices fall back to installed alternatives or a disabled row. Hosts need `mesh.apps`, locale access and app read and launch permissions. |
| `@mesh/vector-clock` | embedded | `src/main.mesh` | English weekday monogram, minute-aligned time and localized long date. Uses `@mesh/clock` and locale access. |
| `@mesh/vector-spectrum` | embedded | `src/main.mesh` | Wide spectrum with size props `width` and `height`. Uses optional `mesh.visualizer` and its read permission. Shows a baseline while silent. |
| `@mesh/modern-bar` | surface | `src/main.mesh` | Dark Modern top bar: workspace buttons, a centre bezel that expands on hover into the player and clock, and a screen-time report from optional `mesh.insights`. |
| `@mesh/modern-reserve` | surface | `src/main.mesh` | Empty top surface that reserves the compact bar height so the Dark Modern player expands over windows. |
| `@mesh/modern-widgets` | surface | `src/main.mesh` | Bottom-layer Dark Modern cards for recent replies and local Git commits, fed by optional `mesh.insights`. |
| `@mesh/glass-widgets` | surface | `src/main.mesh` | Desktop widget board: media, weather, clock, computer stats and notes widgets placed freely and saved per instance. Edit mode drags widgets, resizes them by a corner knob or S/M/L presets inside the card, removes them, and adds more from a widget library; other layouts show fixed cards |
| `@mesh/keybind-help` | surface | `src/main.mesh` | Keyboard shortcuts window opened by `F1`, listing every binding by surface |
| `@mesh/cheatsheet` | surface | `src/main.mesh` | Paged compositor shortcuts with left and right arrow navigation. The window manager's described keybinds in sections and columns of keycaps; reads `mesh.wm-keybinds`; open it with `mesh-shell` IPC `shell:toggle_surface:@mesh/cheatsheet` |
| `@mesh/launchpad` | surface | `src/main.mesh` | Full-screen app grid with search, page dots and arrow navigation |
| `@mesh/window-switcher` | surface | `src/main.mesh` | On-demand overlay listing open windows from `mesh.wm`, most recently used first, with icon, title, application and workspace. It opens on the previous window, so Enter switches back. Focusing a window needs the optional `service.wm.control` grant. Without that grant or the `window-list` feature it lists running applications from `mesh.apps`, the focused one first. Tab, Shift+Tab and the arrow keys cycle and wrap, Enter or a click switches, Escape closes. Every shipped composition with `@mesh/keybind-help` except the Glass ones includes it, hidden until opened. No key opens it by default: set `bind_window_switcher` of `@mesh/hyprland-config` (with its `keybinds` on) or bind a compositor key to `mesh-shell surface toggle switcher` |
| `@mesh/radial-launcher` | surface | `src/main.mesh` | Radial overlay with a retained app ring, a clock hub and media wedges |
| `@mesh/drawing-canvas` | embedded | `src/main.mesh` | Retained drawing commands with path-shaped interactive regions |
| `@mesh/lock-screen` | surface | `src/main.mesh` | Session lock screen on the `lock` surface role: clock, date, the user's avatar or initials and name, a password field with a Caps Lock warning and a shake on a wrong password, a backoff countdown, and optional now-playing and notification-count widgets. Paints the configured wallpaper blurred under a scrim (`--lock-wallpaper-filter`, `--lock-scrim`) and themes its card, field and avatar through contract tokens and `--lock-*` module tokens, which Liquid Glass sets to a frosted panel; shown only while the core session lock is held ([configuration](../configuration/overview.md#session-lock)) |
| `@mesh/glass-power` | surface | `src/main.mesh` | Hidden right-edge power panel: hovering the middle of the edge slides out sleep, restart and power off; restart and power off need a second click |
| `@mesh/halo-orb` | surface | `src/main.mesh` | Always-visible pill with the time, an orb that toggles the radial launcher, a Settings button and the preset switcher |
| `@mesh/glass-dock` | surface | `src/main.mesh` | Glass shelf with running dots, Settings and a searchable Switch preset button before the app grid divider, optional search button (`show_search`), neighboring-icon magnification, compact shelf or vertical application rail |
| `@mesh/app-launcher` | embedded | `src/main.mesh` | Searchable grid and list launcher. Enter in search opens the first match. Shift+Tab reaches Grid then List. Tab or Down enters results, arrows navigate, and Enter opens the focused app. Escape returns to the launcher button. The host chooses which side of its trigger it opens on. Its `launcher` `mesh.navigation.item` (`src/nav-item.mesh`) is a bar button that opens it |
| `@mesh/level-osd` | surface | `src/main.mesh` | Brief volume and brightness indicator driven by live service changes |
| `@mesh/monitor-identify` | surface | `src/main.mesh` | Click-through overlay on every output labelling it with its number, connector and model; shown briefly by Settings > Display > Identify |
| `@mesh/zenith-frame` | surface | `src/main.mesh` | Screen frame with rounded inner corners. The default instance paints it on the bottom layer; `edge` instances (`top`, `right`, `bottom`) reserve those strips so windows sit inside. Hovering the middle of the top strip opens the Zenith dashboard |
| `@mesh/zenith-bar` | surface | `src/main.mesh` | Vertical bar on the selected frame edge. Popovers open toward the desktop on either side. Includes a launcher, workspace dots with a travelling active pill, the active window title read top to bottom, a stacked clock that opens a calendar panel growing out of the bar beside it (date, weather, browsable month, a button into the dashboard), network, Bluetooth and battery status, the preset switcher and a power button that toggles the session drawer |
| `@mesh/zenith-dashboard` | surface | `src/main.mesh` | Drawer from the top frame edge with Dashboard (greeting and uptime, weather, clock, month calendar, load meters, current track), Media and Performance tabs. The path from the top-edge activation point to the drawer stays open during pointer travel. Leaving starts a 400 ms grace period. Escape and the close button dismiss it immediately |
| `@mesh/zenith-session` | surface | `src/main.mesh` | Drawer that grows out of the bar beside its power button, with large suspend, restart and power-off buttons; Escape or an outside click closes it |
| `@mesh/zenith-osd` | surface | `src/main.mesh` | Drawer from the right frame edge with vertical volume and brightness bars, shown briefly when either level changes |
| `@mesh/ledger-workspace` | surface | `src/main.mesh` | Ledger page on the left edge: system state as ruled ledger entries, expandable letters, an uptime balance, the launcher stamp and workspace index tabs |
| `@mesh/ledger-desk` | surface | `src/main.mesh` | Ledger wallpaper: green felt blotter with leather corner pockets and a gold-foil emblem, mirrored to the side `shell.layout.dock_side` leaves free |
| `@mesh/folio-spread` | surface | `src/main.mesh` | Folio magazine spread beneath windows: masthead clock, weather desk, pull-quote media player, application contents page and letters to the editor |
| `@mesh/folio-footnotes` | surface | `src/main.mesh` | Folio running footer: small-caps status footnotes, workspaces as page numbers, the launcher, Settings and the preset switcher |
| `@mesh/paper-page` | surface | `src/main.mesh` | Paper desktop page: hairline clock, date and week, and an agenda with the next `mesh.calendar` events, a `mesh.tasks` to-do list, letters and the playing track |
| `@mesh/paper-margin` | surface | `src/main.mesh` | Paper hairline left margin that opens a typographic drawer on hover |
| `@mesh/amber-tube` | surface | `src/main.mesh` | The amber terminal tube spanning the output beneath windows: bezel, scanlines and vignette, a glowing clock, a system monitor with box-drawing meters, running jobs, a message log and a tape-deck media player |
| `@mesh/amber-status` | surface | `src/main.mesh` | The amber terminal status line along the top of the tube: workspaces, active window, processor, network, a volume meter whose cells set the level, battery and clock |
| `@mesh/amber-console` | surface | `src/main.mesh` | The amber terminal command line along the bottom of the tube: application launch by name, shell commands and function keys for help, applications, Settings, profiles and power, above the bezel nameplate |
| `@mesh/frost-shell` | surface | `src/main.mesh` | The Frost shell's two surfaces, chosen by its `view` prop: `taskbar` (a translucent glass bar with a round start button, one strip of large buttons for pinned and running applications, workspace buttons and a notification area with the profile switcher, notifications, network, volume, battery and a two-line clock; its start menu holds a white pane of pinned and running applications with **All Programs** and a search field, and on the glass beside it the user, Settings, the installed shells, keyboard shortcuts, workspaces, **Shut down** and lock) and `desktop` (a night sky with ribbons of light drawn from gradients and vector paths, shortcut icons, and clock and system gadgets, beneath windows) |
| `@mesh/meadow-shell` | surface | `src/main.mesh` | The Meadow shell's two surfaces, chosen by its `view` prop: `taskbar` (a green start button, quick-launch icons for pinned applications, task buttons for running ones, workspace buttons and a notification area with the profile switcher, notifications, network, volume, battery and clock; its start menu shows the user, pinned and running applications, every installed application, Settings, the installed shells, keyboard shortcuts, workspaces, lock and a turn-off page) and `desktop` (shortcut icons over the selected wallpaper) |
| `@mesh/prompt-shell` | surface | `src/main.mesh` | The Prompt shell's three text-mode surfaces, chosen by its `view` prop: `screen` (a two-pane directory of applications and system facts in double-line frames, beneath windows), `status` (workspaces, active window, network, volume, battery and clock in inverse video along the top) and `line` (a `C:\>` command line with a block cursor, its output window, and a function-key bar for help, the directory, workspaces, profiles, Settings, lock and power) |
| `@mesh/phosphor-rail` | surface | `src/main.mesh` | Phosphor instrument rail on the left edge: launcher, chronometer, workspace channels, processor and memory, volume, battery and signal gauges, and keys for notifications, the lab, Settings, profiles and power |
| `@mesh/phosphor-scope` | surface | `src/main.mesh` | Phosphor desktop instruments beneath windows: graticule backdrop, a workspace radar with a stepped sweep, and an oscilloscope media player with a processor-load second channel |
| `@mesh/phosphor-workspace` | surface | `src/main.mesh` | Phosphor instrument lab drawer beside the rail: epoch decoder, radix viewer, Unix permissions, Unicode reader, RGB decoder and URL component |
| `@mesh/glass-notifications` | surface | `src/main.mesh` | Zenith sets `flat=true` to remove card blur and shadow. Minimal sets `compact=true` for narrower cards using the active theme’s surface, text, border and corner radius without glass effects. The default Glass notification toasts drop from the top centre under the bar, newest on top. The module plays the enabled notification cue for new popups and honors silent notifications. Each new error from `mesh.diagnostics` gets its own toast in the same stack, with a "Details" action that opens Settings → Diagnostics on that issue |
| `@mesh/glass-dashboard` | surface | `src/main.mesh` | Overlay with system meters and history, the current track with a live spectrum, notifications and weather |
| `@mesh/glass-wallpapers` | surface | `src/main.mesh` | Overlay wallpaper picker: tilted carousel and colour strip; applies through `mesh.theme.set_backdrop_image`; not in the glass composition |
| `@mesh/wallpaper-carousel` | surface | `src/main.mesh` | Wallpaper selector widget under the bar: endless strip of tall cards that slide, shrink with distance and pan across `mesh.wallpapers` panoramas |
| `@mesh/wallpaper-parallax` | surface | `src/main.mesh` | Wallpaper picker under the bar: endless strip of five slanted cards that slide while their upright `mesh.wallpapers` panoramas pan in parallax; the glass composition's wallpaper selector, available as `mesh-shell surface toggle wallpapers` |
| `@mesh/dynamic-island` | surface | `src/main.mesh` | A top-centre island that morphs between a compact bar, brief live activities and expanded panels. Compact faces (status, now playing, latest notification, timer or stopwatch) change with the wheel; a 6 px hover strip above it opens Home after 650 ms. Volume, brightness, mute, media, notification, battery and workspace changes play live activities. A tab row reaches the Home, Workspaces, Media, Notifications, Controls (tiles, sliders and Wi-Fi, Bluetooth and audio subpages), Calendar, Clock (timer, stopwatch, world clocks), Weather, Resources, Wallpaper, Capture, Notes, Clipboard, Shortcuts, Search (apps plus a calculator), Launcher and System panels. Notes are single-line quick notes (add, edit, pin, delete; at most 50) kept in the island's `self.storage`. Clipboard lists `mesh.clipboard` history: pressing an entry copies it again, and the panel can remove entries, clear the history or pause recording. Shortcuts is a searchable, read-only list of the compositor's keybind sections (`mesh.wm-keybinds`); its All shortcuts button opens `@mesh/keybind-help`, which lists the shell's own. Home opens Settings inside the island. The `settings`, `launcher`, `search`, `clock`, `calendar`, `control-center`, `notifications`, `wallpapers`, `session`, `notes` and `clipboard` aliases open panels in the same island. Only `bar` controls the whole surface. Ctrl+PageUp/PageDown step through panels. Back, Alt+Left and Escape retrace Settings pages and panels, then collapse Home. The grid button returns directly to Home and × collapses the island. Size changes animate through retained layout, without a layout pass per frame. Faces and panels live in `src/faces/` and `src/panels/`, helpers in its `@mesh/dynamic-island` library. English and Slovak. Inspired by the DynamicShell Quickshell island |
| `@mesh/profile-switcher` | embedded | `src/main.mesh` | Preset switcher trigger; also a `mesh.navigation.item` contribution |
| `@mesh/profile-menu` | embedded | `src/main.mesh` | Popover listing desktop presets. Menus use the active theme’s surface and text colors and reserve space for the scrollbar. Set `flat=false` to opt into popup blur and shadow. Searchable lists keep their size while filtering, so the popup never moves. Choose `side="right"` on a left rail or `side="left"` on a right rail. Both open downward and flip up near the screen bottom. In searchable lists, Ctrl+F from a preset row returns to the filter. **Clear search** restores the full list and focuses the filter. Selecting a preset switches live via `mesh.packages` |

A **desktop preset** is a saved profile combining a layout and a theme. For example, Glass uses a floating bar and dock. Its theme can be Liquid Glass, Nord or another installed theme. Changing the theme in **Appearance** preserves the layout. Choose **Keep for this preset** to save that theme only for the current preset. **Make this the shared theme** applies your selection to presets without their own theme.

**Switch preset** lists each preset with its layout and theme. With more than six installed, search by preset name, layout or theme in any order, or scroll to browse. Enter selects an exact profile ID, a unique exact display name, or the sole remaining result. With several matches, press Down to focus the first result or Up to focus the last. Use the arrow keys to browse, then press Enter to switch. The profiles below include their own compositions and theme defaults.

| Profile | Desktop |
| --- | --- |
| `nocturne`, `liquid-glass` | Floating top panel, date and weather clock, media card and centered application shelf |
| `paper` | A calm e-ink page: one large hairline clock with the date and week, and an agenda column. It lists the next five events from the `.ics` files in `~/.local/share/mesh/calendars`, then a to-do list: type an item and press Enter to add it; tick the box to finish it, click its text to reword it, × to remove it, and **Clear finished items** to tidy up. The list is kept across restarts and shared with other shells' task cards. Letters and the playing track sit below it. All other chrome waits in the hairline left margin: hover it to open a drawer with applications, workspaces, volume, playback, battery and network, letters with **Hold**, Settings and the preset switcher. Flat, square and shadowless. |
| `tapedeck` | Bevelled taskbar with running application buttons, LCD-style clock and bottom application shelf |
| `gruvbox-folio` | A retro magazine spread in the Gruvbox palette. A masthead clock spans the top beside the date, edition and a weather desk. The left page sets the playing track as a pull quote with cover art, a progress rule and **Prev**/**Play**/**Next**. The right page lists applications as a contents page (click one to open it) and notifications as letters to the editor (click one to file it away). A running footer stays above windows with status footnotes (click the volume note to mute, scroll it to adjust), workspaces as page numbers, **Index** for the launcher, Settings and the preset switcher. Choose **Dark** in Settings → Appearance for a charcoal edition. |
| `ledger` | An account-book page bound to the left edge of a green felt blotter. Ruled columns with red margin lines record the time, battery, volume, network, processor, memory, the playing track and letters as ledger entries with typewriter figures, closed by an uptime balance. Click the volume entry to mute and scroll it to adjust; click the letters entry to list them, strike one out, **Strike all** or **Hold post**. Workspaces are coloured index tabs sticking out of the page. The **New entry** stamp opens the launcher. Choose **Dark** in Settings → Appearance for a lamp-lit night ledger. |
| `pocket` | A handheld-style desktop: a lock-screen clock with status chips and a favourite-apps dock on the wallpaper (the first six apps, then a dashed "+N More" button that opens the Apps drawer), and a notification shade pinned to the right edge with round quick toggles, fat volume and brightness sliders, now playing, a notification stack and session buttons. Click the gesture handle (or swipe right) to tuck the shade into a slim rail. |
| `cyanotype` | Draftboard’s measurement tools and contrast proof on a Prussian-blue print with pale cyan lettering, monospaced figures and fine ruled buttons. Choose **Light** in Settings → Appearance for a pale paper proof with dark blue ink. |
| `draftboard` | A drafting sheet with a scale ruler, aspect fitter, baseline grid, print trim, pitch gauge and a whole-pixel column calculator. **Asset sizing** converts a logical width and height to raster pixels at 100–300% display scales, rounding each dimension up. Enter a width or height in the aspect fitter to calculate the other dimension. In Settings → Appearance, choose **High contrast** for brighter markings and outlined controls. **Contrast proof** previews two hex colors and checks AA contrast for normal and large text. [Showcase](https://www.reddit.com/r/unixporn/comments/1x8g9kk/draftpaper_my_own_wayland_compositor_the_desktop/) |
| `graphite` | Spool’s media rack in grayscale with a soft gray ground, dark ink, square keycaps and instant control transitions. [Showcase](https://www.reddit.com/r/unixporn/comments/1ivfd53/rectangle_i_really_really_like_eink/) |
| `spool` | A rack player with previous, play/pause and next keys, a spectrum display, track-specific cue memory, live playback time, ten-second jog controls, quarter-track seek pads and a tap-tempo pad. Liner notes show the cover supplied by the player. Select the track title, artist or album to copy it. Choose **Mark** to save a cue and **Return** to seek back. The × beside the saved time clears it while playback continues. Click the playback clock to toggle elapsed and remaining time. The clock and cue markers show hours once a reading reaches an hour. Streams with unknown duration show elapsed time. Tap twice for a BPM reading. Reset starts a fresh measurement, as does the first tap after a pause of more than three seconds. [Showcase](https://www.reddit.com/r/unixporn/comments/1phv5wy/xfce_arch_user_tries_to_use_media_player_does_it/) |
| `meridian` | The application ribbon scrolls between the clock and Settings. The workspace bank scrolls independently above playback and energy controls. [PADD showcase](https://www.reddit.com/r/unixporn/comments/1xuq0k0/gnome_a_touch_friendly_lcars_theme_padd/) |
| `workbench` | A beveled workstation drawer with a machine plate, processor inventory, selectable graphics adapter names, available memory and percentage of total RAM in use, disk reserve and swap meter. The processor board shows the mean clock reported by sampled logical CPUs and the hardware maximum when available. The swap meter prefers live system readings and falls back to hardware inventory for older providers. The root volume shows space available to applications in GiB or as a percentage of total capacity. With older providers it labels unallocated space separately. [Showcase](https://www.reddit.com/r/unixporn/comments/elq89w) |
| `kiln` | A ceramics studio: a wall of glazed tiles holding a clock, kiln-temperature dials (CPU temperature, load, memory), the outside weather and now playing, above a curved shelf of glazed-pot buttons for apps, workspaces, a calendar jar, music, volume, network, battery, notifications, profiles and session. |
| `amber-crt` | The whole screen is an amber terminal tube in a moulded bezel. A status line runs across the top with workspaces in inverse video, processor, network and battery readouts, a ten-cell volume meter whose cells set the level, and the clock. The command line along the bottom launches an application by name and runs **HELP**, **APPS**, **WS** *n*, **VOL** *n*, **MUTE**, **PLAY**/**NEXT**/**PREV**, **SETUP**, **TIME** and **CLS**; function keys open help, the application directory, Settings, the profile menu and power. The tube shows a glowing clock, a system monitor with box-drawing meters and a processor sparkline, running jobs, a message log and a tape-deck player, under scanlines. |
| `frost` | A glass desktop inspired by late-2000s computers. A translucent taskbar along the bottom carries a round start button, large buttons for pinned and running applications, workspace buttons and a notification area with a two-line clock. The start menu lists applications in a white pane; typing in its search field filters every installed application and Enter starts the first match. Settings, **Switch Shell**, keyboard shortcuts and the workspaces sit on the glass to the right, above **Shut down** (sleep, restart, shut down) and the lock button. The desktop shows ribbons of light on a night sky, with a clock gadget and processor, memory and disk meters in the top right corner. |
| `meadow` | A desktop inspired by early-2000s computers. A blue taskbar along the bottom carries a green start button, quick-launch icons, a button for each running application, workspace buttons and a notification area with the clock. The start menu lists pinned and running applications on the left, with **All Programs** behind them, and Settings, **Switch Shell**, keyboard shortcuts and the workspaces on the right; **Lock** and **Turn Off** sit in its footer, and Turn Off offers stand by, turn off and restart. The default wallpaper is Windows XP’s Bliss photograph. |
| `prompt` | A text-mode desktop inspired by 1980s command-line computers. The screen beneath the windows is a two-pane directory: applications as eight-character file names on the left, date, time, battery, volume, network, processor, memory, disk and the workspaces on the right. A status line runs along the top. The command line at the bottom starts an application by name, with a list of matches to pick from, and runs **DIR** *text*, **WS** *n*, **BAT**, **TIME**, **DATE**, **VOL** *n*, **MUTE**, **MEM**, **SETUP**, **SHELL**, **LOCK**, **EXIT**, **CLS**, **VER** and **HELP**; F1 to F5, F9 and F10 open help, the directory, workspaces, the profile menu, Settings, the lock screen and the power dialog. The theme's light mode is the blue screen with grey dialogs, its dark mode grey on black. |
| `phosphor` | A green instrument cluster. A rail of round gauges on the left edge holds the launcher, a chronometer, workspace channels, a dual processor and memory gauge, a volume gauge that opens a fader, battery, signal bars, notifications, Settings, the profile menu and power. The desktop is a graticule with a radar scope whose contacts are the workspaces (busier ones sit nearer the centre; click one to switch) and a bench oscilloscope that traces the playing track. The **Instrument lab** key slides out the developer tools: epoch decoder, radix viewer, Unix permissions, Unicode reader, RGB decoder and URL component. |
| `sorbet` | A playful pastel desktop: a sprinkle-strewn sorbet wallpaper with a big friendly clock and a cluster of pastel bubbles in the top-right corner that swell on hover into the date, music, workspaces, volume and status, plus app, notification, profile and break (session) bubbles. |
| `switchyard` | A railway switchyard: a transit-map wallpaper, a line along the top whose stations are workspaces and whose signal lamps show network, sound, power and messages, and a split-flap departure board with the clock, now playing and system rows. Scroll the sound signal to change volume; click the messages signal or the buffer stop for notifications and the session menu. |
| `observatory` | Indigo telemetry cards on a dusk gradient with a bottom launcher shelf. The incoming and outgoing charts share a scale and show their respective peaks across the last 30 transfer samples. Pause holds both charts and peak readings while the current rates keep updating. Use the arrows while paused to inspect each pair of rates and its time before the end of the capture. Resume returns to the latest history. Click the unit in Network transfer to switch between binary byte rates and decimal bit rates. The power card labels time to full charge or remaining runtime and hides its meter when no battery is available. The daily forecast names its location, shows a dash for individual missing readings and displays **Unavailable** when the weather service is offline. The instrument grid draws on the [cykler-caelestia showcase](https://www.reddit.com/r/unixporn/comments/1xyw0ia/hyprland_cyklercaelestia_v040_a_graphical/). |
| `bubblegum` | Left sidebar with workspaces, running apps and system controls, weather and media cards, and on the right a month calendar with upcoming events from the `.ics` files in `~/.local/share/mesh/calendars` and a to-do card |
| `island` | A black island at the top centre over the theme wallpaper, and nothing else: it shows the time, workspaces and status, plays live activities on volume, media, notification and battery changes, and grows into one of eighteen panels from its tab row, the wheel or the top edge. Onyx theme. |
| `zenith` | A thin frame around the screen with rounded inner corners and a vertical bar as its left edge. Drawers slide out of the frame: the dashboard from the top (hover the middle of the top edge, or open it from the bar clock's calendar panel), the session menu from the right (the bar's power button) and volume and brightness levels on change. Material 3 tonal palette with dark and light modes. Inspired by the [Caelestia](https://github.com/caelestia-dots/shell) Quickshell shell. |

Draftboard, Kiln, Phosphor, Pocket, Sorbet, Spool, Switchyard
and Workbench scroll within the panel when their controls exceed the
available height.

Each bundled profile starts with its matching theme selected in profile
settings. Appearance can change the theme for that profile. The underlying
composition recommends the matching theme when used by a custom profile.

The glass composition follows the liquid-glass showcase's floating islands,
light rims, refracted translucent cards and raised dock lenses. The clock opens
a month calendar; the rightmost status button opens quick
controls. The bell opens the notification center with Do not disturb, clear,
dismiss and notification actions. Search matches words across the app name, title and body. **Clear search** restores the full list. The dock's search button opens a compact application picker.
The grid button and `mesh-shell surface toggle launcher` open the full-screen
grid. Typing from an app or page control returns focus to search. Exact names,
prefixes and word starts rank ahead of matches inside words. Press Enter in
search to launch the first visible result or use the arrows and dots to browse. The wheel remains available through
`mesh-shell surface toggle wheel`. The bar's
dashboard and wallpaper buttons toggle those overlays. The dashboard closes with
Escape, its close button or a click outside the panel. The wallpaper carousel
is a widget under the bar, centred horizontally, driven by arrows,
PageUp/PageDown and the wheel; Enter, Space or a click on the centre card
applies the wallpaper and closes it, and Escape or a click outside the cards
closes it. Settings, the dashboard, the wallpaper carousel, the grid, the radial launcher
and the dock's application launcher replace one another: opening one hides
whichever of the others is open. Notification toasts
anchor to the top edge and slide down from under the bar.
The media card grows a
spectrum strip while audio plays. Desktop media and weather cards expose a size
button that toggles resize mode: drag the bottom-right handle or focus it and
use arrow keys (10 px, Shift for 1 px); Enter/Escape finishes, and Reset restores
responsive defaults. Explicit component size inputs keep the painted card, its
layout wrapper and the spectrum width synchronized. Custom dimensions
persist per component instance and remain bounded by the output; the spectrum
moves with the media card and follows its width. Both share one position so
their bounds stay together when the board shrinks after editing. Desktop
widgets use the bottom layer, so wallpaper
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
| `@mesh/modern-insights` | backend | `src/main.luau` | `mesh.insights` from a local Python sampler: app durations, workspace commits, response counts, quotes and timed lyrics. Off until its `enabled` setting is set; `spotify_lyrics` is a separate opt-in |
| `@mesh/backlight-brightness` | backend | `src/main.luau` | `mesh.brightness` through `brightnessctl`; level changes arrive through a `fs.watch` of the backlight's `actual_brightness` |
| `@mesh/upower-power` | backend | `src/main.luau` | System battery state from UPower, excluding peripheral batteries |
| `@mesh/hyprland-wm` | backend | `src/main.luau` | Hyprland shell/window-manager integration. Publishes workspaces, the active window and, with `net.socket`, the window list. Without a Hyprland instance signature it starts no `hyprctl` and does not poll; ext-workspace records alone update it |
| `@mesh/device-info` | backend | `src/main.luau` | Linux device information for system/settings surfaces |
| `@mesh/mpris-media` | backend | `src/main.luau` | `mesh.media` through `playerctl`, with per-instance playback controls, cached cover art and fallback to a remaining player when the selected player closes |
| `@mesh/open-meteo-weather` | backend | `src/main.luau` | `mesh.weather` from Open-Meteo, located by settings or IP. Current observations require both measured and apparent temperatures. Incomplete responses leave the last successful observation and its timestamp intact. Hourly points require a reported temperature and timestamp. Publishes `mesh.weather` 1.1 `daily` rows for the next seven local days; a day without both extremes is left out. |
| `@mesh/networkmanager-network` | backend | `src/main.luau` | `mesh.network` through `nmcli` |
| `@mesh/hyprland-apps` | backend | `src/main.luau` | `mesh.apps`: desktop entries joined with Hyprland clients, including pinned status in the installed app list. Window events that arrive together cause one re-read. The desktop directories are listed again when an unindexed application opens a window and every five minutes, and re-indexed only if that listing changed. Activation uses the latest accepted window list. A failed window query keeps the published list and retries after 1 s; three consecutive failures report Hyprland unavailable. Without a Hyprland instance signature it lists installed apps only and does not poll |
| `@mesh/wf-recorder` | backend | `src/main.luau` | `mesh.recorder` through `wf-recorder`. Each attempt reserves a unique `Recordings/recording-XXXXXXXX/` folder in the videos directory and writes `recording.mp4` there. A recorder started outside MESH is noticed by a 30 s `pgrep` check. |
| `@mesh/systemd-session` | backend | `src/main.luau` | `mesh.session` suspend, power off and reboot through `systemctl` |
| `@mesh/status-notifier-tray` | backend | `src/main.luau` | `mesh.tray`: StatusNotifier watcher/host, item state and controls |
| `@mesh/freedesktop-notifications` | backend | `src/main.luau` | `mesh.notifications`: owns `org.freedesktop.Notifications` through `mesh.dbus_serve`. The Glass notification center can pause ordinary popups for 15 minutes or one hour and shows the local resume time. The 1.2 `PopupShown` event identifies a new popup and whether it should be silent. Replacing an existing notification updates it in place. |
| `@mesh/proc-system` | backend | `src/main.luau` | `mesh.system` 1.5 from `/proc`, hwmon, DRM sysfs and `df`, including swap capacity and usage, and root filesystem space available to unprivileged applications. Graphics readings come from the busiest adapter whose driver reports `gpu_busy_percent` (amdgpu); runtime-suspended adapters are not read, and the fields are absent on other drivers. Transfer rates sum changes on non-loopback interfaces present in consecutive samples |
| `@mesh/cava-visualizer` | backend | `src/main.luau` | `mesh.visualizer` spectrum bars from `cava`. Set `wide_spectrum` in the provider namespace for 138 bands. The default is 24. |
| `@mesh/wallpaper-directory` | backend | `src/main.luau` | `mesh.wallpapers` lists Prism Ribbon first when bundled, followed by images in the configured folder. Settings → Appearance shows six choices at a time with **Show more**. The ribbon remains available without the folder. ImageMagick produces thumbnails and 16:9 panoramas. Finished previews publish eight at a time and are remembered in provider storage; with the optional existence-check grant a restart verifies them in one process per hundred images instead of two per image. Transient listing failures keep the last list and retry after 5 s. Refresh and polling detect source edits, keep the last successful previews while replacements load, and retry failed conversions |
| `@mesh/local-tasks` | backend | `src/main.luau` | `mesh.tasks` from the provider's own storage: up to 500 tasks with a title, done state and optional `YYYY-MM-DD` due date; `add`, `toggle`, `remove`, `rename`, `set_due` and `clear_done`. Nothing leaves the machine |
| `@mesh/ics-calendar` | backend | `src/main.luau` | `mesh.calendar` from the `.ics` files of one directory (setting `directory`, default `mesh/calendars` under the XDG data directory; `days_ahead`, default 30). Reads `VEVENT` start, end or duration, summary, location, `STATUS:CANCELLED` and `EXDATE`; repeats daily, weekly (with `BYDAY`), and monthly or yearly on the start's own day, with `INTERVAL`, `COUNT` and `UNTIL`. Other rule parts publish only the first occurrence, a `TZID` time is read as local time, and changed single occurrences (`RECURRENCE-ID`) are skipped. Re-reads changed files once a minute while a component uses it; no network |
| `@mesh/hyprland-keybinds` | backend | `mesh.wm-keybinds` provider: described `hl.bind` calls from the Hyprland Lua config, grouped by `--##! Section` comments; the three config files are read in-process and watched with `mesh.watch_path` (no `sh`/`cat`), re-armed by a 60 s poll after an atomic-replace save or for a file that did not exist yet |
| `@mesh/wl-clipboard-history` | backend | `src/main.luau` | `mesh.clipboard` through wl-clipboard. A `wl-paste --type text --watch` stream runs a fixed script per clipboard change; the provider keeps the last 25 distinct text copies (2,048 bytes each, longer ones marked `truncated`) in memory only, so nothing is written to disk and the history ends with the provider. Copies flagged by a password manager (`CLIPBOARD_STATE=sensitive` or the `x-kde-passwordManagerHint` type) and non-text or whitespace-only copies are skipped. `copy` hands the entry to `wl-copy`. The watcher restarts 10 s after it exits. Needs the compositor's data-control protocol |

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
| `@mesh/tasks-interface` | interface | `mesh.tasks` task list contract: titled tasks, done state, optional due date |
| `@mesh/calendar-interface` | interface | `mesh.calendar` contract: upcoming events (start, finish, all-day, title, location) in start order |
| `@mesh/wm-keybinds-interface` | interface | `mesh.wm-keybinds` compositor keybind contract: sections of described binds |
| `@mesh/recorder-interface` | interface | `mesh.recorder` screen-recording contract |
| `@mesh/clipboard-interface` | interface | `mesh.clipboard` clipboard-history contract: recent text entries newest first, `copy`, `remove`, `clear` and `set_paused`; reading and control are both elevated capabilities |
| `@mesh/session-interface` | interface | `mesh.session` suspend, power-off and reboot contract |
| `@mesh/insights-interface` | interface | `mesh.insights` desktop activity summaries, chart samples and timed lyrics |
| `@mesh/liquid-glass` | theme | Quiet frosted glass tinted by the wallpaper, a fine light rim, a shallow `circle` bezel, 16 px cards, white text and blue accents. Tunes `@mesh/glass-material`. |
| `@mesh/glossy-glass` | theme | Glossy glass: blurred, bubble-like translucent pills with a narrow `squircle` lens edge, neutral tints and blue accents. Tunes `@mesh/glass-material`. |
| `@mesh/neon-signal` | theme | Cyberpunk palette with near-black surfaces, cyan focus and red indicators. Overrides Launchpad, Glass settings and compact control tokens. |
| `@mesh/ink` | theme | Near-black panels, graphite insets, crisp white type and blue selection; the Dark Modern theme (`modules/themes/dark-modern`) |
| `@mesh/midnight` | theme | Midnight blue windows with cobalt edges, lavender text and a soft blue halo |
| `@mesh/frutiger-aero` | theme | Frutiger Aero palette: frosted-white glass, sky and aqua blues, grass-green accents, Noto Sans; light (default) and dark modes; tunes `@mesh/glass-material` |
| `@mesh/vitrum` | theme | Vitrum palette, after the niri glass shell: lit-from-within glass tinted by a violet accent with a mint second hue, rounded parts, Inter; dark (default) and light modes; tunes `@mesh/glass-material` |
| `@mesh/prism` | theme | Graphite surfaces, pearl text, blue accents and a bundled spectral ribbon wallpaper |
| `@mesh/nocturne` | theme | Nocturne palette on Material surfaces: deep violet tonal surfaces, mint second hue, orange tertiary, generous rounding, Inter; dark only |
| `@mesh/paper` | theme | Paper palette on Material surfaces: warm cream, ink text, deep green accent, hairline borders, Fraunces brand face; light only |
| `@mesh/tapedeck` | theme | Tapedeck palette: grey chrome, navy accent, square corners, black outlines, hard offset shadows and a bevel on glass pills; IBM Plex Mono; light only |
| `@mesh/bubblegum` | theme | Light theme with pastel pink and lavender fills, raspberry, violet and teal accents, plum outlines, hard offset shadows, large radii, Fredoka and Nunito |
| `@mesh/zenith` | theme | Zenith palette, after the Caelestia Quickshell shell: Material 3 tonal surfaces from a periwinkle seed with an orchid third hue, Rubik, 12–25 px rounding, springy drawer motion; dark (default) and light modes; tunes `@mesh/glass-material` to solid surfaces |
| `@mesh/onyx` | theme | Onyx palette on Material surfaces, after the DynamicShell Quickshell island: a pitch-black, slightly translucent island, magenta, orchid and coral accents, 13 px `--window-*` rounding; dark (default) and light modes |
| `@mesh/amber-crt` | theme | Amber terminal: amber phosphor on a dark tube, square corners, UbuntuMono, inverse-video selection and stepped instant motion |
| `@mesh/frost` | theme | Cool glass late-2000s look: pale translucent title surfaces, cool white pages, sky-blue and teal accents, softly rounded controls and blurred window frames; light mode only |
| `@mesh/meadow` | theme | Bright early-2000s look: saturated blue title surfaces, warm cream panels, green and orange accents, small rounded bevelled controls and soft shadows; light mode only |
| `@mesh/prompt` | theme | Text mode: sixteen colours, square corners, monospace type, hard one-cell shadows and no motion; light mode is a blue screen with grey dialog boxes, dark mode grey on black |
| `@mesh/phosphor` | theme | Green phosphor instrument panel: black-green glass, round controls, Space Mono, cyan second trace and slow phosphor-decay motion |
| `@mesh/display-interface`, `@mesh/input-interface`, `@mesh/power-profile-interface`, `@mesh/time-interface`, `@mesh/bluetooth-interface`, `@mesh/idle-interface` | interface | `module.json` | `mesh.display` (outputs, scale, orientation via `set_transform` with transforms 0–7, HDR, adaptive sync, night light), `mesh.input` (pointer, touchpad, cursor), `mesh.power-profile`, `mesh.time` (time zone, NTP), `mesh.bluetooth`, `mesh.idle` (caffeine, idle timers, lock policy) |
| `@mesh/hyprland-display`, `@mesh/hyprland-input` | backend | `src/main.luau` | Hyprland providers over `hyprctl eval` and `hyprsunset` (started for night light when none runs, ending with the shell); input options are read from Hyprland's request socket (`getoption` through `hyprctl` only without it); the night-light temperature is taken from the hyprsunset MESH started and read through `hyprctl` only for one it did not (at most every 5 minutes at idle, at once after an event or command); changes are runtime-only, so the last values (including each output's transform) persist in `self.storage` and are re-applied at start. Every monitor rule restates the output's transform; `set_transform` keeps the output's top-left corner and pushes aside any output its new logical box overlaps, in one eval, while `set_layout` entries may carry `transform` (and omit `x`/`y`) and are refused if they overlap. `mesh.display` 1.3 profiles are stored in provider storage (`profiles`): `save_profile(name, primary)` captures every connected output's mode, position, scale, transform and HDR plus global adaptive sync; `apply_profile(name)` and `apply_config(outputs, adaptive_sync)` apply them in one eval, match outputs by description (make, model, serial) rather than connector name, ignore outputs that are not connected, leave unnamed outputs alone and refuse overlaps; state exposes `profiles` (with `matches_connected` and the resolved `primary` connector) and `active_profile`. A profile with `auto` set is applied when the connected monitors change to exactly its set. Without a Hyprland instance signature they report unavailable and neither poll nor spawn `hyprctl` |
| `@mesh/power-profiles-daemon`, `@mesh/timedatectl-time`, `@mesh/bluetoothctl-bluetooth` | backend | `src/main.luau` | power-profiles-daemon properties over D-Bus, `timedatectl` and BlueZ `bluetoothctl` providers (with the optional BlueZ `dbus.read` grants, Bluetooth state is read over D-Bus instead of by one process per device); power profiles and Bluetooth refresh on D-Bus signals |
| `@mesh/default-apps-interface`, `@mesh/autostart-interface` | interface | `module.json` | `mesh.default-apps`: `categories`, each with its first MIME type or URL scheme, the `current` desktop entry id and the `candidates` that can handle it; `set_default(category, app)` and `refresh()`. `mesh.autostart`: `entries` with `id`, `name`, `command`, `icon`, `enabled` and `removable`; `add(app)`, `remove(id)`, `set_enabled(id, enabled)` and `refresh()`. Reading is standard, changing is elevated |
| `@mesh/xdg-default-apps` | backend | `src/main.luau` | `mesh.default-apps` from installed desktop entries and `xdg-mime`. A handler is an entry that declares the category's first type; terminals are entries in the `TerminalEmulator` category and the choice is stored as the `x-scheme-handler/terminal` association. `set_default` runs `xdg-mime default` for every type of the category the entry declares. Reads only for consumers and on `refresh`; it does not poll |
| `@mesh/xdg-autostart` | backend | `src/main.luau` | `mesh.autostart` from `$XDG_CONFIG_HOME/autostart` and each `$XDG_CONFIG_DIRS/autostart`. An entry is off when it has `Hidden=true` or `X-GNOME-Autostart-enabled=false`; switching writes both keys, to a user copy when the entry is a system one, so only entries without a system file are removable. `add` copies an installed application's desktop entry. Files are written by one fixed shell script that takes an action and a file name without directories, and holds no glob because a shell grant may contain no `*`. Reads only for consumers and on `refresh`; it does not poll |
| `@mesh/compositor-interface` | interface | `module.json` | `mesh.compositor`: whether MESH manages compositor configuration, which parts, the shell binds and the generated file's state; methods `apply`, `install_include` |
| `@mesh/hyprland-config` | backend | `src/main.luau` | Off by default; every shipped shell turns it on (window look only; `@mesh/glass` adds keybinds and glass). Writes `~/.config/hypr/mesh/generated.lua` (binds to `mesh-shell` actions, window colors and decoration from the theme's `--window-*` tokens with the user's `window` values over them, animations and rendering) and applies it with `hyprctl eval`; regenerates on theme, profile and settings changes. Hyprland keeps it across reloads only after `install_include` appends one loader line to `hyprland.lua`. See the [compositor integration guide](../guides/compositor-integration.md) |
| `@mesh/hypridle-idle` | backend | `src/main.luau` | Runs a MESH-owned hypridle while "Let MESH manage idle" is on. If a timer changes during a config write, the daemon starts with the latest settings. Turn off any other hypridle first. Caffeine holds a `systemd-inhibit --what=idle` lock, which any hypridle honours, until it is turned off or the shell exits |
| `@mesh/network-details-interface`, `@mesh/hardware-interface`, `@mesh/audio-devices-interface` | interface | `module.json` | `mesh.network-details` (connection details, scan results, saved networks, VPN, hotspot), `mesh.hardware` (model, processor, memory, graphics, disks), `mesh.audio-devices` (outputs, inputs and per-application streams) |
| `@mesh/nmcli-network-details`, `@mesh/sysfs-hardware`, `@mesh/wpctl-audio-devices` | backend | `src/main.luau` | Network details reads NetworkManager’s cached access points over D-Bus (falling back to `nmcli`) and requests a Wi-Fi scan on explicit refresh; access-point strength, last-scan and bitrate changes re-read only the scan list. Hardware reads `/sys`, `/proc`, `df` and `lspci`. Audio devices uses `wpctl`; without PipeWire its retries back off from 3 s to 60 s |
| `@mesh/audio` | library | Audio presentation model, `require("@mesh/audio/model")`: `volume()` gives the default output as `available`, `percent`, `level`, `muted`, `state`, `icon` and `text`; `set`, `nudge`, `step`, `raise`, `lower`, `set_muted` and `toggle_mute` act on it and do nothing without a service. The consumer declares `mesh.audio` and its capabilities; a view writes `volume = computed(audio.volume)` |
| `@mesh/brightness` | library | Brightness presentation model, `require("@mesh/brightness/model")`: `level()` gives the display backlight as `available`, `percent`, `state`, `icon` and `text`; `set`, `nudge` and `step` act on it and do nothing without a service |
| `@mesh/power` | library | Power presentation model, `require("@mesh/power/model")`: `battery()` gives `available`, `present` (false for a desktop on mains), `percent`, `charging`, `low`, `critical`, `state`, `icon`, `text`, `minutes` (to full while charging, to empty otherwise), `watts` and `health`; `LOW_PERCENT` and `CRITICAL_PERCENT` are the thresholds |
| `@mesh/bluetooth` | library | Bluetooth presentation model, `require("@mesh/bluetooth/model")`: `status()` gives the adapter as `available`, `powered`, `scanning`, `state`, `icon`, `connected` (how many devices) and `device` (the first connected device's name); `devices()` lists paired then nearby devices once each as `id`, `name` (the address when unnamed), `kind`, `icon`, `paired`, `connected`, `state` and `battery`; `set_enabled`, `toggle`, `scan` and `toggle_connection` act on it and do nothing without a service |
| `@mesh/presets` | library | Desktop preset names and layout descriptions, `require("@mesh/presets/model")`, shared by the preset switcher and Settings |
| `@mesh/clock` | library | Clock presentation model, `require("@mesh/clock/model")`: `parts(now)` turns an `os.time()` value (the current time when omitted) into plain data in the shell's one hour cycle, `mesh.locale.hour_cycle()` — `h12`, `hour`, `hour24`, `minute`, `second`, the zero-padded `hh`, `mm`, `ss` and their six `digits` for flap and segment displays, `period` (`AM`/`PM`, empty in the 24-hour cycle), `day_part`, the date numbers `year`, `month`, `day`, `weekday`, `yearday`, `days_in_year`, the zero-padded `dd` and `mo`, and the locale's `time`, `weekday_name`, `weekday_short`, `month_name` and `month_short`; `day_part(hour24)` names the part of the day. It reads no service, holds no state and starts no timer: each view keeps its own ticker |
| `@mesh/network` | library | Network presentation model, `require("@mesh/network/model")`: `status()` gives the primary connection as `available`, `connected`, `kind` (`wifi`, `ethernet` or `none`), `state` (`unavailable`, `offline`, `ethernet` or `wifi`), `limited` (connected without full connectivity), `wifi_enabled`, `ssid`, `interface`, `name` (the SSID on Wi-Fi, the device on a wire), `strength` (whole 0..100, 0 off Wi-Fi) and `icon`; `networks()` lists the scanned Wi-Fi networks as `id`, `ssid`, `strength`, `secured`, `connected` and `icon`; `strength(value)` and `icon(strength)` are the rounding and the signal ladder (excellent from 66, ok from 33, weak below); `set_wifi_enabled`, `toggle_wifi`, `scan` and `connect` act on it and do nothing without a service |
| `@mesh/media` | library | Media presentation model, `require("@mesh/media/model")`: `now_playing(now)` gives the controlled player's track as `available`, `has_track` (a titled track), `playing`, `state` (`unavailable`, `playing`, `paused` or `stopped`), `title`, `artist`, `album`, `art` (cover path), `player`, `position` and `length` in seconds, `progress` (0..1, 0 when the length is unknown) and `icon` (the play/pause control's glyph); `position(now)` is the published position advanced by the time since it was sampled while playing, for a view's own ticker; `duration(seconds)` formats `3:07` or `1:02:45`; `toggle`, `next`, `previous` and `seek` act on the player and do nothing without a service |
| `@mesh/workspaces` | library | Window-manager presentation model, `require("@mesh/workspaces/model")`: `status()` gives `available`, `state`, `active`, `count` and `occupied`; `list(opts)` returns normalized workspace entries (`id`, `name`, `label`, `slot`, `windows`, `occupied`, `active`, `focused`, `visible`, `urgent`, `output`, `index`) with optional `min_slots`/`max_slots` padding; `window(opts)` summarizes the focused window (`available`, `focused`, `title`, `text` with optional UTF-8 `max_chars` truncation and `fallback`, `app_id`, `class`, `app`); `focus(id)` switches workspaces and does nothing without a service |
| `@mesh/system` | library | System presentation model, `require("@mesh/system/model")`: focused readers `cpu()`, `memory()`, `disk()`, `gpu()`, `network(opts)` and `uptime()`, plus `snapshot(opts)` composing all six; formatting helpers `percent`, `ratio`, `bytes`, `rate` (binary, decimal or bit rates) and `uptime_parts` |
| `@mesh/weather` | library | Weather presentation model, `require("@mesh/weather/model")`: `current()` gives `available`, `state`, `location`, `condition`, `is_day`, `unit`, `temperature`, `feels_like`, optional `high`/`low`/`humidity`/`wind_speed`/`sunrise`/`sunset`/`uv_max`, `updated_at`, preformatted `*_text`/`*_short` strings and `icon`; `hourly(limit)` and `daily(limit)` normalize forecast rows; `icon(condition, is_day)` and `degrees(value, unit)` are the icon lookup and degree formatter; `refresh()` triggers a provider fetch and does nothing without a service |
| `@mesh/tasks` | library | Task list model, `require("@mesh/tasks/model")`: `list(now)` gives the tasks with `overdue`, and `open` and `done` counts; `date_parts(due)` and `date_after(now, days)` handle due dates; `add`, `toggle`, `remove`, `rename`, `set_due` and `clear_done` call the service when it is available |
| `@mesh/calendar` | library | Calendar model, `require("@mesh/calendar/model")`: `upcoming(now, limit)` gives unfinished events in start order with their local `day` and `days_away`; `busy_days()` is the set of local days holding an event; `day_of(instant)`; `refresh()` |
| `@mesh/notifications` | library | Notifications presentation model, `require("@mesh/notifications/model")`: `status()` gives `available`, `dnd`, `dnd_until`, `count`, `popup_count`, `count_text` (capped at `"99+"`), `has_unread`, `has_critical`, `state` and `icon`; `list(opts)` returns normalized notifications (`popup_only`, `limit`, `max_actions`); `on_popup_shown(cb)` subscribes to `PopupShown` events; `set_dnd`, `toggle_dnd`, `dismiss`, `invoke`, `hide_popup`, `clear` and `snooze(minutes)` act on the service and do nothing while unavailable |
| `@mesh/drawing` | library | Luau path helpers and drawing command validation for `@mesh/drawing-canvas` |
| `@mesh/glass-material` | library | Shared surface gradients, translucent fills, text, accents, rims, hovers, shadows and `--glass-backdrop-{pill,card,dock,panel,flare,lens}` blur/refraction materials, plus strip, menu, tile, range-bar, clock-hand and today-accent roles; defaults derive from any theme, with Liquid Glass and Frutiger Aero tuning them |
| `@mesh/crt-material` | library | Shared cathode-ray display roles (`--crt-bezel`, `--crt-screen`, `--crt-phosphor`, `--crt-halo`, `--crt-scanline`, `--crt-vignette` and related); the amber-crt and phosphor themes tune them |
| `@mesh/shell-ui-interface` | interface | Named UI extension-point contracts a host surface renders foreign module UI into |
| `@mesh/icons-default` | icon-pack | Default semantic icon mappings |
| `@mesh/icons-material-symbols` | icon-pack | Material Symbols font and codepoint mappings |

## Compositions

A composition module (`mesh.kind: "composition"`) binds root component
instances, surface placement, and provider selection into one named, active
desktop layout. See [module-system §5](../spec/01-module-system.md).

| Module | Kind | Contribution |
| --- | --- | --- |
| `@mesh/aero` | composition | Blue glass taskbar and meadow desktop. |
| `@mesh/wayhorn` | composition | Aurora ribbons, analog gadget and graphite taskbar. |
| `@mesh/glass-chooser` | composition | Choose a shell from a glass panel. |
| `@mesh/cyberpunk` | composition | Signal trace and numbered command deck. |
| `@mesh/bnsplit` | composition | Edge bar and corner timestamp. |
| `@mesh/blackbox` | composition | Bevelled toolbar and desktop utilities. |
| `@mesh/macshell` | composition | Mountain glass menu, calendar and music dock. |
| `@mesh/anserin` | composition | Twin orbital panels and a floating player. |
| `@mesh/rammi` | composition | Paper telemetry and mechanical illustration. |
| `@mesh/drift` | composition | Expanding media capsule and floating dock. |
| `@mesh/eidos` | composition | Switch between notch, island and full bar. |
| `@mesh/pocket-dots` | composition | Pixel clock and wallpaper reveal. |
| `@mesh/prism-desktop` | composition | Prism shelf, wallpaper and Settings. Activate with `mesh-shell profile use prism`. Click the shelf clock for media, connectivity, display, sound and session controls. |
| `@mesh/halo` | composition | The orb opens the wheel and the launcher shortcut opens the app grid |
| `@mesh/minimal` | composition | `mesh-shell profile use minimal` opens the desktop with a top capsule. Click it for vertical levels, quick toggles, notifications and a wallpaper strip. Use the wheel or arrow keys to adjust either level. Browse thumbnails with Left and Right, press Enter to apply and Up to return to the wallpaper button. |
| `@mesh/lickintosh` | composition | `mesh-shell profile use lickintosh` pairs fixed weather and calendar cards with a right-side control center. |
| `@mesh/forest` | composition | `mesh-shell profile use forest` uses `@mesh/forest-night`, the split media bar, system dashboard, power menu, the lock screen’s `forest` prop and Settings’ `start_on_appearance` style controls. |
| `@mesh/vector` | composition | Run `mesh-shell profile use vector` for the fixed midnight desktop, angular app picker, clock, spectrum and Glass dock. Return with `mesh-shell profile use glass`. |
| `@mesh/dark-modern` | composition | Dark Modern desktop with an expanding media bezel, activity cards and music lock screen. Activate with `mesh-shell profile use dark-modern`. |
| `@mesh/glass` | composition | Liquid-glass desktop: glass bar, desktop cards, dock, notification toasts, dashboard and wallpaper carousel; recommends the liquid glass theme |
| `@mesh/zenith-desktop` | composition | Zenith frame, left bar, top dashboard drawer, right session and level drawers, notification toasts, wallpaper and Settings; recommends the Zenith theme. Activate with `mesh-shell profile use zenith`. |
| `@mesh/amber-crt-desktop` | composition | Amber terminal tube, status line and command line, and Settings; recommends the Amber CRT theme |
| `@mesh/frost-desktop` | composition | Frost taskbar with its start menu, aurora desktop with gadgets, notifications, Settings, keyboard shortcuts and the lock screen; recommends the Frost theme (`paired`) |
| `@mesh/meadow-desktop` | composition | Meadow taskbar with its start menu, painted desktop, notifications, Settings, keyboard shortcuts and the lock screen; recommends the Meadow theme (`paired`) |
| `@mesh/prompt-desktop` | composition | Prompt text-mode screen, status line and command line, notifications, Settings and the lock screen; recommends the Prompt theme (`paired`) |
| `@mesh/phosphor-desktop` | composition | Phosphor instrument rail, radar and oscilloscope desktop, instrument lab drawer and Settings; recommends the Phosphor theme |
| `@mesh/island` | composition | The dynamic island over the theme-coloured `@mesh/glass-wallpaper`, with Settings, the inspector, keybind help and the lock screen; recommends the Onyx theme. Activate with `mesh-shell profile use island`. |
| `@mesh/desk` | composition | The default desktop: a top navigation bar (app launcher, preset switcher, workspaces; brightness, volume, notifications, theme, battery and settings) over the theme-coloured `@mesh/glass-wallpaper`, notification toasts and a settings window, bound to the PipeWire and backlight providers |

## Desktop references

Open **Settings → Desktop presets** or run `mesh-shell profile use <id>`.
The profiles use MESH components and services. The links document design
sources. No upstream installers or boot configuration are needed.

| Profile ID | Reference | Related resources |
| --- | --- | --- |
| `vector` | [KDE picker](https://www.reddit.com/r/unixporn/comments/1w2afj0/kde_my_2nd_ever_linux_rice/) | [KDE-Plasmoid-wip](https://github.com/gatiep1256-netizen/KDE-Plasmoid-wip) · [Control Station](https://github.com/EliverLara/kde-control-station) |
| `minimal` | [SuperShell](https://www.reddit.com/r/QuickShell/comments/1ynngxw/supershell_minimal_morphing_overlay_shell/) | [SuperShell](https://github.com/d1rshan/supershell) |
| `lickintosh` | [Poseidon blur](https://www.reddit.com/r/hyprland/comments/1yoqg9y/poseidon_a_new_blur_for_hyprland_quickshell/) | [Lickintosh](https://github.com/kelian-4/lickintosh) |
| `forest` | [MangoWM](https://www.reddit.com/r/QuickShell/comments/1yozif9/mangowm_i_guess_im_in_quickshells_ricing/) | [dotfiles](https://github.com/deridray/dotfiles) · [Walkthrough](https://youtu.be/6jxcPtg3Cmk) |
| `macshell` | [MacShell](https://www.reddit.com/r/QuickShell/comments/1yjpinn/ive_been_using_macshell_on_my_manjaro_setup_for/) | [MacShell](https://github.com/0-ss/MacShell) |
| `drift` | [Dynamic island](https://www.reddit.com/r/LinuxPorn/comments/1yomts2/costume_apple_dynamic_notch_and_island_insipred/) | [Drift](https://github.com/arberMi/drift-shell) |
| `eidos` | [Plasma overlay](https://www.reddit.com/r/QuickShell/comments/1yi9o1e/i_built_a_quickshell_shell_that_runs_on_top_of/) | [Eidos](https://github.com/Appaxaap/Eidos) |
| `dark-modern` | [Impasto](https://www.reddit.com/r/QuickShell/comments/1y1xnae/impasto_liquid_glass_a_bezel_bar_and_lyrics_on/) | [Impasto](https://github.com/andreumassanet/impasto) · [Wallpapers](https://github.com/andreumassanet/impasto/tree/main/home/.local/share/wallpapers) |
| `anserin` | [Space panels](https://www.reddit.com/r/QuickShell/comments/1yhcetb/hyprland_2_spacethemed_panels_ai_agent_panel/) | [Anserin](https://github.com/lukpednoi/Anserin) |
| `bnsplit` | [Daily driver](https://www.reddit.com/r/QuickShell/comments/1xzp5wr/my_daily_driver_setup/) | [dotfiles](https://github.com/bnsplits/dotfiles) |
| `lickintosh` | [Lickintosh release](https://www.reddit.com/r/hyprland/comments/1xx0lqk/lickintosh_is_available_the_most_advance_macos/) | [Lickintosh](https://github.com/kelian-4/lickintosh) |
| `pocket-dots` | [Wallpaper transitions](https://www.reddit.com/r/QuickShell/comments/1xq8ufn/wallpaper_transitions_drawn_by_quickshell_outline/) | [WallpaperFx](https://github.com/diegoMalagrida/pocket-dots/blob/main/home/.config/quickshell/WallpaperFx.qml) |
| `cyberpunk` | [Cyberdeck](https://www.reddit.com/r/QuickShell/comments/1xalf19/hyprland_cyberpunk_inspired_quickshell/) | [Cyberpunk shell](https://github.com/AndreaNec/Cyberpunk-quickshell) |
| `rammi` | [Paper desktop](https://www.reddit.com/r/unixporn/comments/1yrgki0/kde_plasma_i_had_to_build_a_rice_cooker_before_i/) | [Rammi](https://github.com/nicsplosion/rammi) · [dotfiles](https://github.com/nicsplosion/dotfiles) |
| `blackbox` | [Blackbox concepts](https://www.reddit.com/r/unixporn/comments/1yrkf3n/blackbox_some_theme_concepts/) | Post only |
| `glass-chooser` | [Glass boot menu](https://www.reddit.com/r/unixporn/comments/1yr44r0/oc_grub_made_a_liquid_glass_theme_you_can/) | [Liquid Glass GRUB](https://github.com/jotavital/liquid-glass-grub) |
| `aero` | [Frutiger Aero](https://www.reddit.com/r/unixporn/comments/1yq63sh/cinnamon_my_frutiger_aero_theme/) | [XP decorations](https://github.com/B00merang-Project/Windows-XP) |
| `wayhorn` | [Vista shell](https://www.reddit.com/r/unixporn/comments/1yhucmn/wayhorn_02_release_a_windows_vista_shell_for_linux/) | [Wayhorn](https://github.com/MeraMadness/Wayhorn) |

Cyberpunk uses the standard Launchpad and Settings surfaces. Neon Signal
sets `--launcher-*` on `@mesh/launchpad`, `--glass-settings-*` on
`@mesh/glass-material` and `--console-*` on `@mesh/compact-controls` for the
Forest control layout. Themes can override these colours, radii and shadows
without changing actions, keyboard navigation or placement.

Aero and Wayhorn select the `edition` prop on both Frost surfaces.
Aero and Meadow use the [Windows XP Bliss bitmap](https://github.com/bartekl1/windows-ui-assets/blob/main/Wallpapers/Windows%20XP/Desktop/Bliss.bmp) saved losslessly as `~/Pictures/Wallpapers/Bliss.png` on this machine. All three Frost editions honor the profile wallpaper. With no wallpaper Aero uses solid blue and the other editions draw their ribbons.
MacShell sets `mountain` on the Lickintosh weather and calendar widgets.
Anserin uses local network, system and playback data. The right panel has
no agent connection. Glass Chooser switches the active MESH profile.
Pocket Dots draws a temporary outline of the selected wallpaper before
revealing its colours. Photo profiles use local files in
`~/Pictures/Wallpapers` and can be customized through the wallpaper picker.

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

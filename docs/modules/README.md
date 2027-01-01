# Shipped Modules

The [full index](#full-index) at the end is generated from every `module.json`
under `modules/`; run `tools/module-index` after adding, removing or
redescribing a module. `tools/module-index --check` fails when it is stale. The
sections before it are hand-written notes on selected modules and profiles.

All shipped defaults are ordinary modules. They receive no hidden privilege
from their `@mesh` scope and may be replaced by compatible third-party modules.

## UI modules

All modules in this table are `ui` modules. Placement is `surface` when the module declares default
`mesh.surface` placement and `embedded` when other components or profiles mount it.

| Module | Placement | Entrypoint | Purpose |
| --- | --- | --- | --- |
| `@mesh/navigation-bar` | surface | `src/main.mesh` | Top bar with start, center and end `mesh.navigation.item` regions. It uses `on_demand`, so Tab works after a click or `mesh-shell focus @mesh/navigation-bar` ([10 §3](../spec/10-keyboard.md)). Click the clock or press Enter to browse the calendar. Escape returns focus to the clock. |
| `@mesh/workspaces-widget`, `@mesh/window-title-widget`, `@mesh/clock-widget`, `@mesh/brightness-widget`, `@mesh/volume-widget`, `@mesh/dnd-widget`, `@mesh/theme-widget`, `@mesh/language-widget`, `@mesh/battery-widget`, `@mesh/settings-widget` | embedded | `src/main.mesh` | Independent `mesh.navigation.item` contributions any bar can host; per-instance props come from profile placements. `@mesh/dnd-widget` toggles do-not-disturb, or with `panel` opens the notification list with a do-not-disturb switch and clear-all |
| `@mesh/clock-widget/calendar` | component | `src/calendar.mesh` | Localized month card used by the navigation clock. Pass `now={stamp}` in Unix seconds from the host ticker. The clock popup, XP and Frost use Page Up and Page Down to browse, and Home to return to today. The card reads no events. |
| `@mesh/dnd-widget/inbox` | component | `src/inbox.mesh` | Notification centre shared by the DND widget and the XP and Frost trays. It exposes app grouping, individual actions, Do Not Disturb, dismissal and an explicit Clear all button. Set `active` while open so closed trays do not materialize messages. |
| `@mesh/privacy-indicator` | embedded | `src/main.mesh` | Read-only microphone and camera badge. Embed `<PrivacyIndicator />` or place `@mesh/privacy-indicator:privacy` in a navigation slot. The badge follows the active edge and uses its own `service.audio-devices.read` grant. It disappears when disabled or when no input is known to be active. |
| `@widgets/media-pill` | embedded | `src/main.mesh` | Compact now-playing pill with play/pause and a live elapsed time, written in TypeScript: the reference for `mesh.use`, method calls and `mesh.every` in JS components; a `mesh.navigation.item` contribution |
| `@mesh/audio-popover` | embedded | `src/main.mesh` | Audio control surface: the output level, and `@mesh/volume-mixer` behind a disclosure button |
| `@widgets/focus-timer` | embedded | `src/main.mesh` | Focus timer for any bar: a control that opens a dial with focus rounds, short breaks and a long break. Props set the lengths, the rounds, `auto_start`, `silence` (do not disturb while focusing; a mute the user made is left alone) and the panel colours. A running session is stored by its end time, so it survives reloads; the closed control wakes once a minute. `@widgets/focus-timer/session` has the rules |
| `@widgets/load-runner` | embedded | `src/main.mesh` | A small cat for any bar that sleeps while the processor is quiet and runs faster as load rises. Props set its colours, height and an optional percentage. It draws nothing new while asleep; moving costs a few percent of a core, so no shipped bar hosts it. `@widgets/load-runner/pace` has the thresholds |
| `@mesh/volume-mixer` | embedded | `src/main.mesh` | Volume and mute per playing application, plus the output device choice; streams of one application share a row. Expanding a route brings the choices into view. Long lists scroll within the row. Props `show_outputs`, `show_routes` (per-application routing, enabled in Settings) and `max_level` (up to 150). Colour props `accent`, `ink`, `quiet_ink` and `fill` take the host's own tokens. A host lists it in `uses.modules` and embeds `<VolumeMixer />`; the mixer reads `mesh.audio-devices` under its own grants, so the host needs no audio-devices capability. Its data and actions come from `@mesh/audio/mixer`, which any shell can use directly |
| `@mesh/quick-settings` | embedded | `src/main.mesh` | Quick settings surface |
| `@mesh/overlay-kit` | embedded | `src/gallery.mesh` | Shared context menu (`@mesh/overlay-kit/menu`) and confirmation or one-field dialog (`@mesh/overlay-kit/dialog`) for any shell, drawn from the kit's `--overlay-*` tokens. A host calls `show(ref, …)` on the bound instance; Escape, outside presses, Tab wrapping and focus return are handled for it. Its root is a sample of both for theme authors. See [the elements guide](../frontend/elements.md#shared-context-menu-and-dialog) |
| `@mesh/settings` | surface | `src/main.mesh` | Settings window with toolbar search and four sidebar groups. Hosts can import `@mesh/settings/panel` with `embedded={true}` to supply their own navigation and call `previousPage()` through `bind:this`. Every page uses the grouped-list kit in `components/kit/` (page head with breadcrumb, hero, groups, rows, chips, empty states; themes tune it through `--glass-settings-group-*` and `--glass-settings-hero-*`); continuous values (brightness, colour temperature, scale, pointer speed, text size, volumes, banner duration, idle timers) are sliders that preview while dragging and write on release or a key step. Data-driven pages with list → detail drill-down (Wi-Fi, Bluetooth, Sound devices, Display, Power, Notifications, Language & Time, Accessibility, Apps, Privacy, Desktop presets, About, Storage, Users) live in `components/prefs-page.mesh`; Appearance, Keyboard, Modules, Diagnostics, Default apps (`components/default-apps-page.mesh`) and Startup apps (`components/startup-page.mesh`) have their own components. Default apps lists the `mesh.default-apps` categories (browser, mail, file manager, terminal, images, video, audio, text) with each one's installed handlers as a radio group and calls `set_default`; Startup apps lists `mesh.autostart` entries with a switch each and Remove for the user's own, and adds an installed app found by name in `mesh.apps`. Both ask their provider to re-read when opened. Display adds an editable output arrangement (`components/display-arrangement.mesh`, geometry in `lib/arrange.luau`) with drag, arrow-key and button moves that snap monitors edge to edge and apply through `mesh.display.set_layout`, numbered monitor tiles and an Identify button that briefly shows `@mesh/monitor-identify`, a primary-display choice that writes `shell.outputs.primary`, and a choice of four rotations with or without horizontal reflection for the selected monitor. A Display profiles group (`components/display-profiles.mesh`) saves, lists, applies, renames and deletes named configurations with an apply-automatically switch. With `mesh.display` 1.5, the [confirmation strip](../spec/08-settings.md#display-confirmation) lets you keep or revert profile, mode, refresh rate, scale, HDR, enablement and orientation changes. The provider reverts after 15 seconds even when Settings closes. Sound opens with an output hero and master volume, lists output and input devices, and hosts `@mesh/volume-mixer` for the playing applications; Apps and Privacy show twelve rows at a time with Show more, and Apps can be searched; Power with a battery hero; Desktop presets shows profiles as preview tiles. Diagnostics lists `mesh.diagnostics` issues with severity, module, summary, expandable detail and source path, dismisses them, and opens itself on a `reveal` request. Above them it lists the modules `mesh.diagnostics` reports as degraded or unavailable, with the reason, missing dependencies and fix suggestion. A write the provider refuses is explained in a notice at the top of the page, and the control shows the stored value again; toolbar search ignores case and accents |
| `@mesh/debug-inspector` | surface | `src/main.mesh` | Six views for inspecting the running shell. Ctrl+Tab cycles views, and Previous and Next page through modules, surfaces and backend timings. The module filter matches identifiers, declared dependencies, resources and diagnostics. It skips private settings and instance schemas. Profiling starts only on request. |
| `@mesh/composition-editor` | surface | `src/main.mesh` | Replaceable visual editor for author-declared component slots |
| `@mesh/text-selection-proof` | surface | `src/main.mesh` | Selectable text sample for testing pointer selection and Ctrl+C. The heading and instructions stay outside the selection. |
| `@mesh/touch-gesture-proof` | surface | `src/main.mesh` | Gesture pad with a live result for trackpad, touch, pointer and keyboard input. |
| `@mesh/blur-test` | surface | `src/main.mesh` | Four translucent colour bands with an 18 px backdrop blur and a solid unblurred reference. Disabled by default. |
| `@mesh/opacity-test` | surface | `src/main.mesh` | Four white bands at 5, 15, 30 and 50 percent opacity without compositor blur. Disabled by default. |
| `@mesh/language-popover` | embedded | `src/main.mesh` | Embeddable language chooser |
| `@mesh/theme-selector` | embedded | `src/main.mesh` | Embeddable theme chooser. Opening the popover loads any theme catalog details omitted from the snapshot. |
| `@prism/shelf` | surface | `src/main.mesh` | Bottom workspace and status capsule with an app launcher and tiled control center |
| `@glass/bar` | surface | `src/main.mesh` | Floating panels, menu strip, taskbar or workspace rail. The Glass islands layout centers a single time and date button between media and weather. The right side shows up to three tray icons, prioritizing active items, and a menu for all registered items. Right-click an icon or use the three-dot button in the list for app actions. The tray hides when empty. Quick Settings includes Caffeine, notifications, volume and brightness. Clicking the clock opens the calendar and notifications. |
| `@observatory/instruments` | surface | `src/main.mesh` | CPU trace, charge estimate, transfer rates, day and year progress, forecast and lunar almanac. The almanac follows local midnight until you choose a day. Choose Today to resume. |
| `@atlas/bar` | surface | `src/main.mesh` | Shared workspace, media and profile controls. Hover Drift to expand the player. Use Change layout on Eidos to cycle between notch, island and bar. |
| `@atlas/desktop` | surface | `src/main.mesh` | Bottom-layer instruments, app shortcuts and artwork. The composition sets the `variant` prop. |
| `@glass/selector` | surface | `src/main.mesh` | Scrollable shell picker. Tab into the list, move with Up, Down, Home or End, and press Enter to apply. |
| `@compact/bar` | surface | `src/main.mesh` | Top bar with a central dashboard trigger. The `variant` prop selects Minimal’s recording indicator, Lickintosh’s notch or Forest’s media and status islands. |
| `@compact/controls` | surface | `src/main.mesh` | Control Center. The active theme supplies colors through `--dial-*`, `--tile-*` and `--console-*`. Match the bar’s `variant` with `minimal`, `lickintosh` or `forest`. Click the center of the bar to open it and Escape to dismiss. Lickintosh slides the controls down from below the top bar and back up on dismissal. |
| `@prompt/island` | surface | `src/main.mesh` | Top-centre panel with an app search, a wallpaper grid, a power strip and a recorder strip. The `launcher`, `wallpapers`, `session` and `recorder` aliases each open one; typing `>` in the app search lists the others. |
| `@widgets/audio-flyout` | embedded | `src/main.mesh` | Output, input and per-application volume with device choice. Anchor to a button with `anchor_ref`. Set `width` and `offset_x` to align the panel. The `onopen` handler reports its state. A pending slider value expires when its streams disappear or change. |
| `@glass/controls` | embedded | `components/glass-button.mesh` | A button with typed `label`, `icon`, `icon_size`, `variant`, `active`, `disabled`, `hidden` and `aria_label` props. Supply `onclick` to activate it and give an icon-only button an `aria_label`. |
| `@widgets/power-flyout` | embedded | `src/main.mesh` | Brightness, power profiles and battery statistics. Anchor to a button with `ref="power"`. |
| `@lickintosh/widgets` | surface | `src/main.mesh` | Fixed weather forecast and current month calendar on the bottom layer. |
| `@bubblegum/cards` | surface | `src/main.mesh` | Bubblegum desktop cards on the right edge of the bottom layer: a browsable month with the week number, dots on days that hold `mesh.calendar` events and the next three events, and a `mesh.tasks` to-do list. Tick a task to finish it, click its name to rename it, click the due chip to step through today, tomorrow, next week and none, × to remove it. Right-click, the Menu key or Shift+F10 on a name opens a menu with the same actions, and Clear finished asks first; both come from `@mesh/overlay-kit`. Prop `top_offset` |
| `@tapedeck/shelf` | surface | `src/main.mesh` | A rack of cassettes on the left of the bottom layer, one per `mesh.places` entry: the home folder, the standard folders, and the user's own folders and files, told apart by the stripe on the label. Click or Enter opens one; right-click, the Menu key, Shift+F10 or a long press opens its menu (Open, Rename…, Remove shortcut for the user's own, Add shortcut…, Check folders again); F2 renames and Delete asks before removing. The blank tape adds a shortcut by path. A tape whose target is gone stays, dimmed, and a refused action is explained on the strip beside the rack. The rack takes a second, third or fourth column when its tapes would run past the output's work area. Props: `top_offset`, `columns` (the least it uses, 1 to 4), `show_home`, `show_extras` (Desktop, Public and Templates). Colours and label faces are the module's `--shelf-*` tokens; menus and dialogs come from `@mesh/overlay-kit` |
| `@vector/canvas` | surface | `src/main.mesh` | Fixed bottom-layer desktop. Fits the three Vector components into the work area above the dock. |
| `@vector/picker` | embedded | `src/main.mesh` | Seven app buttons expand on hover or keyboard focus. The angled panel draws the keyboard focus border. String props `files`, `terminal`, `browser`, `chat`, `games`, `library` and `music` select preferred desktop IDs without the .desktop suffix. Missing choices fall back to installed alternatives or a disabled row. Hosts need `mesh.apps`, locale access and app read and launch permissions. |
| `@vector/clock` | embedded | `src/main.mesh` | English weekday monogram, minute-aligned time and localized long date. Uses `@mesh/clock` and locale access. |
| `@vector/spectrum` | embedded | `src/main.mesh` | Wide spectrum with size props `width` and `height`. Uses optional `mesh.visualizer` and its read permission. Shows a baseline while silent. |
| `@modern/bar` | surface | `src/main.mesh` | Dark Modern top bar: workspace buttons, a centre bezel that expands on hover into the player and clock, and a screen-time report from optional `mesh.insights`. |
| `@modern/reserve` | surface | `src/main.mesh` | Empty top surface that reserves the compact bar height so the Dark Modern player expands over windows. |
| `@modern/widgets` | surface | `src/main.mesh` | Bottom-layer Dark Modern cards: a market quote from optional `mesh.quotes` that names its instrument and window, and recent replies and local Git commits from `mesh.insights`. |
| `@glass/widgets` | surface | `src/main.mesh` | Desktop widget board: media, weather, clock, computer stats and notes widgets placed freely and saved per instance. Edit mode drags widgets, resizes them by a corner knob or S/M/L presets inside the card, removes them, and adds more from a widget library; other layouts show fixed cards |
| `@mesh/keybind-help` | surface | `src/main.mesh` | Shortcut editor opened by `F1` or Settings → Keyboard. Search, record or reset an action and reassign automatic keys. |
| `@widgets/cheatsheet` | surface | `src/main.mesh` | Paged compositor shortcuts with left and right arrow navigation. The window manager's described keybinds in sections and columns of keycaps; reads `mesh.wm-keybinds`; open it with `mesh-shell` IPC `shell:toggle_surface:@widgets/cheatsheet` |
| `@launcher/launchpad` | surface | `src/main.mesh` | Full-screen app grid with search, page dots and arrow navigation |
| `@widgets/window-switcher` | surface | `src/main.mesh` | On-demand overlay listing open windows from `mesh.wm`, most recently used first, with icon, title, application and workspace. It opens on the previous window, so Enter switches back. The switcher waits for the compositor to release the overlay before focusing the chosen window. Reopening cancels a pending selection. Focusing a window needs the optional `service.wm.control` grant. Without that grant or the `window-list` feature it lists running applications from `mesh.apps`, the focused one first. Tab, Shift+Tab and the arrow keys cycle and wrap, Enter or a click switches, Escape closes. Every shipped composition with `@mesh/keybind-help` except the Glass ones includes it, hidden until opened. No key opens it by default: set `bind_window_switcher` of `@mesh/hyprland-config` (with its `keybinds` on) or bind a compositor key to `mesh-shell surface toggle switcher` |
| `@launcher/radial` | surface | `src/main.mesh` | Radial overlay with a retained app ring, a clock hub and media wedges |
| `@widgets/drawing-canvas` | embedded | `src/main.mesh` | Retained drawing commands with path-shaped interactive regions |
| `@mesh/lock-screen` | surface | `src/main.mesh` | Session lock screen on the `lock` surface role: clock, date, the user's avatar or initials and name, a password field with a Caps Lock warning and a shake on a wrong password, a backoff countdown, and optional now-playing and notification widgets. The latter shows only a count by default. Settings can hide it or add the latest title. Paints the configured wallpaper blurred under a scrim (`--lock-wallpaper-filter`, `--lock-scrim`) and themes its card, field and avatar through contract tokens and `--lock-*` module tokens, which Liquid Glass sets to a frosted panel; shown only while the core session lock is held ([configuration](../configuration/overview.md#session-lock)) |
| `@mesh/auth-prompt` | surface | `src/main.mesh` | Administrator access dialog on the `auth-prompt` surface role: the polkit message, the program that asks with its path and process, its command, the action id, a choice of users, the password field with Caps Lock and retry notes, and how many requests wait. Drawn from `@mesh/overlay-kit`'s `--overlay-*` tokens plus `--auth-*` for the scrim, width and icon; shown only by the core agent ([guide](../guides/authentication-agent.md)) |
| `@glass/power` | surface | `src/main.mesh` | Hidden right-edge power panel: hovering the middle of the edge slides out sleep, restart and power off; restart and power off need a second click |
| `@halo/orb` | surface | `src/main.mesh` | Always-visible pill with the time, an orb that toggles the radial launcher, a Settings button and the preset switcher |
| `@glass/dock` | surface | `src/main.mesh` | Glass shelf with running dots, Settings and a searchable Switch preset button before the app grid divider, optional search button (`show_search`), neighboring-icon magnification, compact shelf or vertical application rail |
| `@mesh/app-launcher` | embedded | `src/main.mesh` | Searchable grid and list launcher. Enter in search opens the first match. Shift+Tab reaches Grid then List. Tab or Down enters results, arrows navigate, and Enter opens the focused app. Escape returns to the launcher button. The host chooses which side of its trigger it opens on. Its `launcher` `mesh.navigation.item` (`src/nav-item.mesh`) is a bar button that opens it |
| `@mesh/level-osd` | surface | `src/main.mesh` | Brief volume and brightness indicator driven by live service changes |
| `@mesh/automation-consent` | surface | `src/main.mesh` | Prompt that asks whether a program may read, or read and control, the shell ([11 §2.2](../spec/11-automation-ipc.md#22-consent)). It opens while a request waits, starts focus on “Don't allow” and enables the other answers after 0.8 s. Themes restyle it through `--automation-consent-*` |
| `@mesh/monitor-identify` | surface | `src/main.mesh` | Click-through overlay on every output labelling it with its number, connector and model; shown briefly by Settings > Display > Identify |
| `@zenith/frame` | surface | `src/main.mesh` | Screen frame with rounded inner corners. The default instance paints it on the bottom layer; `edge` instances (`top`, `right`, `bottom`) reserve those strips so windows sit inside. Hovering the middle of the top strip opens the Zenith dashboard |
| `@zenith/bar` | surface | `src/main.mesh` | Vertical bar on the selected frame edge. Popovers open toward the desktop on either side. Includes a launcher, workspace dots with a travelling active pill, the active window title read top to bottom, a stacked clock that opens a calendar panel growing out of the bar beside it (date, weather, browsable month, a button into the dashboard), network, Bluetooth and battery status, the preset switcher and a power button that toggles the session drawer |
| `@zenith/dashboard` | surface | `src/main.mesh` | Drawer from the top frame edge with Dashboard (greeting and uptime, weather, clock, month calendar, load meters, current track), Media and Performance tabs. The path from the top-edge activation point to the drawer stays open during pointer travel. Leaving starts a 400 ms grace period. Escape and the close button dismiss it immediately |
| `@zenith/session` | surface | `src/main.mesh` | Drawer that grows out of the bar beside its power button, with large suspend, restart and power-off buttons; Escape or an outside click closes it |
| `@zenith/osd` | surface | `src/main.mesh` | Drawer from the right frame edge with vertical volume and brightness bars, shown briefly when either level changes |
| `@ledger/workspace` | surface | `src/main.mesh` | Ledger page on the left edge: system state as ruled ledger entries, expandable letters, an uptime balance, the launcher stamp and workspace index tabs |
| `@ledger/desk` | surface | `src/main.mesh` | Ledger wallpaper: green felt blotter with leather corner pockets and a gold-foil emblem, mirrored to the side `shell.layout.dock_side` leaves free |
| `@folio/spread` | surface | `src/main.mesh` | Folio magazine spread beneath windows: masthead clock, weather desk, pull-quote media player, application contents page and letters to the editor |
| `@folio/footnotes` | surface | `src/main.mesh` | Folio running footer: small-caps status footnotes, workspaces as page numbers, the launcher, Settings and the preset switcher |
| `@paper/page` | surface | `src/main.mesh` | Paper desktop with a hairline clock, date, week, and scrollable agenda of `mesh.calendar` events, `mesh.tasks` items, letters and the playing track. Event dates and times have separate lines. An unavailable calendar is identified separately from an empty one. |
| `@paper/margin` | surface | `src/main.mesh` | Paper hairline left margin that opens a typographic drawer on hover |
| `@amber/tube` | surface | `src/main.mesh` | The amber terminal tube spanning the output beneath windows: bezel, scanlines and vignette, a glowing clock, a system monitor with box-drawing meters, running jobs, a message log and a tape-deck media player |
| `@amber/status` | surface | `src/main.mesh` | The terminal status line shows workspaces, the active window, CPU, network, battery, messages and time. Click a volume cell to set the level. Narrow outputs keep the workspace strip scrollable and retain Settings, sound and time. |
| `@amber/console` | surface | `src/main.mesh` | The amber terminal command line along the bottom of the tube: application launch by name, shell commands and function keys for help, applications, Settings, profiles and power, above the bezel nameplate |
| `@frost/shell` | surface | `src/main.mesh` | The Frost shell's two surfaces, chosen by its `view` prop: `taskbar` (a translucent glass bar with a round start button, one strip of large buttons for pinned and running applications, workspace buttons and a notification area with the profile switcher, a notification centre opened by the bell, network, volume, battery and a two-line clock that opens a month calendar beside an analog clock; its start menu holds a white pane of pinned and running applications with **All Programs** and a search field, and on the glass beside it the user, Settings, the installed shells, keyboard shortcuts, workspaces, **Shut down** and lock) and `desktop` (a night sky with ribbons of light drawn from gradients and vector paths, shortcut icons, and clock and system gadgets, beneath windows) |
| `@xp/shell` | surface | `src/main.mesh` | The Windows XP shell's three surfaces, chosen by its `view` prop: `taskbar` (Start button, quick launch with **Show desktop**, one button per open window that focuses it or minimizes it when it already has focus, with a window menu on right click, workspace buttons, and a notification area with an inbox opened by the bell, a volume popup, a clock that opens a calendar, and one yellow balloon at a time for notifications and shell errors, pointing at its tray icon), `desktop` (shortcut icons over the wallpaper, or a drawn hill without one) and `turnoff` (the Turn Off Computer dialog, opened from the Start menu). Without a window list from `mesh.wm` the buttons stand for running applications. Colors come from its `--xp-*` tokens, which each `@xp/theme` scheme sets. |
| `@prompt/shell` | surface | `src/main.mesh` | The Prompt shell's three text-mode surfaces, chosen by its `view` prop: `screen` (a two-pane directory of applications and system facts in double-line frames, beneath windows), `status` (workspaces, active window, network, volume, battery and clock in inverse video along the top) and `line` (a `C:\>` command line with a block cursor, its output window, and a function-key bar for help, the directory, workspaces, profiles, Settings, lock and power) |
| `@phosphor/rail` | surface | `src/main.mesh` | Phosphor instrument rail on the left edge: launcher, chronometer, workspace channels, processor and memory, volume, battery and signal gauges, and keys for notifications, the lab, Settings, profiles and power |
| `@phosphor/scope` | surface | `src/main.mesh` | Phosphor desktop instruments beneath windows: graticule backdrop, a workspace radar with a stepped sweep, and an oscilloscope media player with a processor-load second channel |
| `@phosphor/workspace` | surface | `src/main.mesh` | Phosphor instrument lab drawer beside the rail: epoch decoder, radix viewer, Unix permissions, Unicode reader, RGB decoder and URL component |
| `@glass/notifications` | surface | `src/main.mesh` | Zenith sets `flat=true` to remove card blur and shadow. Minimal sets `compact=true` for narrower cards using the active theme’s surface, text, border and corner radius without glass effects. Glass banners appear under the bar by default. The selected corner controls stack direction, with the newest banner nearest the edge. Banner privacy applies to active and departing cards. Each new error from `mesh.diagnostics` gets its own toast in the same stack, with a "Details" action that opens Settings → Diagnostics on that issue |
| `@glass/dashboard` | surface | `src/main.mesh` | Overlay with system meters and history, the current track with a live spectrum, notifications and weather |
| `@glass/wallpaper` | surface | `src/main.mesh` | Shows the backdrop shared by glass panels. A missing or unreadable image restores the themed gradient and glows. |
| `@glass/wallpapers` | surface | `src/main.mesh` | Tilted carousel and colour strip. Browse with Left and Right and confirm with Enter. A swatch applies immediately. Refresh keeps the preview by path. |
| `@wallpaper/carousel` | surface | `src/main.mesh` | Wallpaper selector widget under the bar: endless strip of tall cards that slide, shrink with distance and pan across `mesh.wallpapers` panoramas |
| `@wallpaper/parallax` | surface | `src/main.mesh` | The glass composition opens this picker with `mesh-shell surface toggle wallpapers`. Arrows or scrolling browse the panoramas. Enter, Space or a click on the centre card applies the original file. When one card fits, the caption offers navigation buttons. |
| `@island/dynamic-island` | surface | `src/main.mesh` | A top-centre island that morphs between a compact bar, brief live activities and expanded panels. Compact faces (status, now playing, latest notification, timer or stopwatch) change with the wheel; a 6 px hover strip above it opens Home after 650 ms. Volume, brightness, mute, media, notification, battery and workspace changes play live activities. A tab row reaches the Home, Workspaces, Media, Notifications, Controls (tiles, sliders and Wi-Fi, Bluetooth and audio subpages), Calendar, Clock (timer, stopwatch, world clocks), Weather, Resources, Wallpaper, Capture, Notes, Clipboard, Shortcuts, Search (apps plus a calculator), Launcher and System panels. Workspaces shows each workspace as a miniature of its output: every window `mesh.wm` lists with a rectangle is drawn at its place and size with its application's icon and, where it fits, its title, floating windows above tiled ones; these are layout sketches from the window list, not images of the windows. Pressing a window focuses it (its workspace without `service.wm.control`), pressing the rest of a miniature or its heading opens the workspace. Output sizes come from `mesh.display`, else from the extent of the windows; windows without rectangles are listed as icons and a provider without a window list leaves the window counts. Notes are single-line quick notes (add, edit, pin, delete; at most 50) kept in the island's `self.storage`. Clipboard lists `mesh.clipboard` history: pressing an entry copies it again, and the panel can remove entries, clear the history or pause recording. Shortcuts is a searchable, read-only list of the compositor's keybind sections (`mesh.wm-keybinds`); its All shortcuts button opens `@mesh/keybind-help`, which lists the shell's own. Home opens Settings inside the island. The `settings`, `launcher`, `search`, `clock`, `calendar`, `control-center`, `notifications`, `wallpapers`, `session`, `notes` and `clipboard` aliases open panels in the same island. Only `bar` controls the whole surface. Ctrl+PageUp/PageDown step through panels. Back, Alt+Left and Escape retrace Settings pages and panels, then collapse Home. The grid button returns directly to Home and × collapses the island. Size changes animate through retained layout, without a layout pass per frame. Faces and panels live in `src/faces/` and `src/panels/`, helpers in its `@island/dynamic-island` library. English and Slovak. Inspired by the DynamicShell Quickshell island |
| `@mesh/profile-switcher` | embedded | `src/main.mesh` | Preset switcher trigger; also a `mesh.navigation.item` contribution |
| `@mesh/profile-menu` | embedded | `src/main.mesh` | Popover listing desktop presets. Menus use the active theme’s surface and text colors and reserve space for the scrollbar. Set `flat=false` to opt into popup blur and shadow. Searchable lists keep their size while filtering, so the popup never moves. Choose `side="right"` on a left rail or `side="left"` on a right rail. Both open downward and flip up near the screen bottom. In searchable lists, Ctrl+F from a preset row returns to the filter. **Clear search** restores the full list and focuses the filter. Selecting a preset switches live via `mesh.packages` |

A **desktop preset** is a saved profile combining a layout and a theme. For example, Glass uses a floating bar and dock. Its theme can be Liquid Glass, Nord or another installed theme. Changing the theme in **Appearance** preserves the layout. Choose **Keep for this preset** to save that theme only for the current preset. **Make this the shared theme** applies your selection to presets without their own theme.

**Switch preset** lists each preset with its layout and theme. With more than six installed, search by preset name, layout or theme in any order, or scroll to browse. Enter selects an exact profile ID, a unique exact display name, or the sole remaining result. With several matches, press Down to focus the first result or Up to focus the last. Use the arrow keys to browse, then press Enter to switch. The profiles below include their own compositions and theme defaults.

| Profile | Desktop |
| --- | --- |
| `nocturne`, `liquid-glass` | Floating top panel, date and weather clock, media card and centered application shelf |
| `paper` | A calm e-ink page: one large hairline clock with the date and week, and an agenda column. It lists the next five events from the `.ics` files in `~/.local/share/mesh/calendars`, then a to-do list: type an item and press Enter to add it; tick the box to finish it, click its text to reword it, × to remove it, and **Clear finished items** to tidy up. The list is kept across restarts and shared with other shells' task cards. Letters and the playing track sit below it. All other chrome waits in the hairline left margin: hover it to open a drawer with applications, workspaces, volume, playback, battery and network, letters with **Hold**, Settings and the preset switcher. Flat, square and shadowless. |
| `tapedeck` | Bevelled taskbar with running application buttons, LCD-style clock and bottom application shelf; a rack of cassette shortcuts to the user's folders and chosen files on the left of the desktop |
| `gruvbox-folio` | A retro magazine spread in the Gruvbox palette. A masthead clock spans the top beside the date, edition and a weather desk. The left page sets the playing track as a pull quote with cover art, a progress rule and **Prev**/**Play**/**Next**. The right page lists applications as a contents page (click one to open it) and notifications as letters to the editor (click one to file it away). A running footer stays above windows with status footnotes (click the volume note to mute, scroll it to adjust), workspaces as page numbers, **Index** for the launcher, Settings and the preset switcher. Choose **Dark** in Settings → Appearance for a charcoal edition. |
| `ledger` | An account-book page bound to the left edge of a green felt blotter. Ruled columns with red margin lines record the time, battery, volume, network, processor, memory, the playing track and letters as ledger entries with typewriter figures, closed by an uptime balance. Click the volume entry to mute and scroll it to adjust; click the letters entry to list them, strike one out, **Strike all** or **Hold post**. Workspaces are coloured index tabs sticking out of the page. The **New entry** stamp opens the launcher. Choose **Dark** in Settings → Appearance for a lamp-lit night ledger. |
| `pocket` | A handheld-style desktop: a lock-screen clock with status chips and a favourite-apps dock on the wallpaper (the first six apps, then a dashed "+N More" button that opens the Apps drawer), and a notification shade pinned to the right edge with round quick toggles, fat volume and brightness sliders, now playing, a notification stack and session buttons. Click the gesture handle (or swipe right) to tuck the shade into a slim rail. |
| `cyanotype` | Draftboard’s measurement tools and contrast proof on a Prussian-blue print with pale cyan lettering, monospaced figures and fine ruled buttons. Choose **Light** in Settings → Appearance for a pale paper proof with dark blue ink. |
| `draftboard` | A drafting sheet with a scale ruler, aspect fitter, baseline grid, print trim, pitch gauge and a whole-pixel column calculator. **Asset sizing** converts a logical width and height to raster pixels at 100–300% display scales, rounding each dimension up. Enter a width or height in the aspect fitter to calculate the other dimension. In Settings → Appearance, choose **High contrast** for brighter markings and outlined controls. **Contrast proof** previews two hex colors and checks AA contrast for normal and large text. [Showcase](https://www.reddit.com/r/unixporn/comments/1x8g9kk/draftpaper_my_own_wayland_compositor_the_desktop/) |
| `graphite` | A media rack in grayscale with a soft gray ground, dark ink, square keycaps and instant control transitions. [Showcase](https://www.reddit.com/r/unixporn/comments/1ivfd53/rectangle_i_really_really_like_eink/) |
| `meridian` | The application ribbon scrolls between the clock and Settings. The workspace bank scrolls independently above playback and energy controls. [PADD showcase](https://www.reddit.com/r/unixporn/comments/1xuq0k0/gnome_a_touch_friendly_lcars_theme_padd/) |
| `workbench` | A beveled workstation drawer with a machine plate, processor inventory, selectable graphics adapter names, available memory and percentage of total RAM in use, disk reserve and swap meter. The processor board shows the mean clock reported by sampled logical CPUs and the hardware maximum when available. The swap meter prefers live system readings and falls back to hardware inventory for older providers. The root volume shows space available to applications in GiB or as a percentage of total capacity. With older providers it labels unallocated space separately. [Showcase](https://www.reddit.com/r/unixporn/comments/elq89w) |
| `kiln` | A ceramics studio: a wall of glazed tiles holding a clock, kiln-temperature dials (CPU temperature, load, memory), the outside weather and now playing, above a curved shelf of glazed-pot buttons for apps, workspaces, a calendar jar, music, volume, network, battery, notifications, profiles and session. |
| `amber-crt` | The whole screen is an amber terminal tube in a moulded bezel. A status line runs across the top with workspaces in inverse video, processor, network and battery readouts, a ten-cell volume meter whose cells set the level, and the clock. The command line along the bottom launches an application by name and runs **HELP**, **APPS**, **WS** *n*, **VOL** *n*, **MUTE**, **PLAY**/**NEXT**/**PREV**, **SETUP**, **TIME** and **CLS**; function keys open help, the application directory, Settings, the profile menu and power. The tube shows a glowing clock, a system monitor with box-drawing meters and a processor sparkline, running jobs, a message log and a tape-deck player, under scanlines. |
| `frost` | A glass desktop inspired by late-2000s computers. A translucent taskbar along the bottom carries a round start button, large buttons for pinned and running applications, workspace buttons and a notification area with a two-line clock. The start menu lists applications in a white pane; typing in its search field filters every installed application and Enter starts the first match. Settings, **Switch Shell**, keyboard shortcuts and the workspaces sit on the glass to the right, above **Shut down** (sleep, restart, shut down) and the lock button. The desktop shows ribbons of light on a night sky, with a clock gadget and processor, memory and disk meters in the top right corner. |
| `windows-xp` | Windows XP. A taskbar along the bottom carries the Start button, quick launch, one button per open window, workspace buttons and a notification area, where notifications open as yellow balloons; the two-column Start menu holds pinned and other programs, **All Programs**, a search field, My Computer, Control Panel and **Turn Off Computer**. Pick one of the seven schemes in Settings → Appearance. With the [title bar plugin](../guides/compositor-integration.md#title-bars) installed, every Hyprland window gets the scheme's title bar. |
| `prompt` | A text-mode desktop inspired by 1980s command-line computers. The screen beneath the windows is a two-pane directory: applications as eight-character file names on the left, date, time, battery, volume, network, processor, memory, disk and the workspaces on the right. A status line runs along the top. The command line at the bottom starts an application by name, with a list of matches that grows up from the prompt, best match nearest, and runs **DIR** *text*, **WS** *n*, **BAT**, **TIME**, **DATE**, **VOL** *n*, **MUTE**, **MEM**, **SETUP**, **SHELL**, **LOCK**, **EXIT**, **CLS**, **VER** and **HELP**; F1 to F5, F9 and F10 open help, the directory, workspaces, the profile menu, Settings, the lock screen and the power dialog. The theme's light mode is the blue screen with grey dialogs, its dark mode grey on black. |
| `phosphor` | A green instrument cluster. A rail of round gauges on the left edge holds the launcher, a chronometer, workspace channels, a dual processor and memory gauge, a volume gauge that opens a fader, battery, signal bars, notifications, Settings, the profile menu and power. The desktop is a graticule with a radar scope whose contacts are the workspaces (busier ones sit nearer the centre; click one to switch) and a bench oscilloscope that traces the playing track. The **Instrument lab** key slides out the developer tools: epoch decoder, radix viewer, Unix permissions, Unicode reader, RGB decoder and URL component. |
| `sorbet` | A playful pastel desktop: a sprinkle-strewn sorbet wallpaper with a big friendly clock and a cluster of pastel bubbles in the top-right corner that swell on hover into the date, music, workspaces, volume and status, plus app, notification, profile and break (session) bubbles. |
| `observatory` | Indigo telemetry cards on a dusk gradient with a bottom launcher shelf. The incoming and outgoing charts share a scale and show their respective peaks across the last 30 transfer samples. Pause holds both charts and peak readings while the current rates keep updating. Use the arrows while paused to inspect each pair of rates and its time before the end of the capture. Resume returns to the latest history. Click the unit in Network transfer to switch between binary byte rates and decimal bit rates. The power card labels time to full charge or remaining runtime and hides its meter when no battery is available. The daily forecast names its location, shows a dash for individual missing readings and displays **Unavailable** when the weather service is offline. The instrument grid draws on the [cykler-caelestia showcase](https://www.reddit.com/r/unixporn/comments/1xyw0ia/hyprland_cyklercaelestia_v040_a_graphical/). |
| `bubblegum` | Left sidebar with workspaces, running apps and system controls, weather and media cards, and on the right a month calendar with upcoming events from the `.ics` files in `~/.local/share/mesh/calendars` and a to-do card |
| `island` | A black island at the top centre over the theme wallpaper, and nothing else: it shows the time, workspaces and status, plays live activities on volume, media, notification and battery changes, and grows into one of eighteen panels from its tab row, the wheel or the top edge. Onyx theme. |
| `zenith` | A thin frame around the screen with rounded inner corners and a vertical bar as its left edge. Drawers slide out of the frame: the dashboard from the top (hover the middle of the top edge, or open it from the bar clock's calendar panel), the session menu from the right (the bar's power button) and volume and brightness levels on change. Material 3 tonal palette with dark and light modes. Inspired by the [Caelestia](https://github.com/caelestia-dots/shell) Quickshell shell. |

Draftboard, Kiln, Phosphor, Pocket, Sorbet and Workbench scroll within the panel when their controls exceed the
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

### Connection and playback permissions

The bundled graph includes these optional permissions. An installation
with a custom graph can enable each feature separately. Run
`mesh-shell permissions <module>` to review the commands. Copy just the
listed entries from that provider's `mesh.uses.optionalCapabilities` into
its existing array in `config/module.json` under `mesh.capabilityApprovals`.
Keep the existing entries. The Settings pages explain missing permissions.

| Settings | Provider | Entries to copy |
| --- | --- | --- |
| Wi-Fi & Network → saved connection → Edit connection settings | [`@mesh/nmcli-network-details`](../../modules/backend/nmcli-network-details/module.json) | The two `exec.argv:nmcli` entries containing `uuid`. These read and modify the saved IPv4, DNS and metering values. Reconnect when ready to apply changes. |
| Bluetooth → paired device → Rename device | [`@mesh/bluetoothctl-bluetooth`](../../modules/backend/bluetoothctl-bluetooth/module.json) | The `dbus.read` entries for `Adapter1` and `Device1`, plus `exec.argv:busctl` for `Device1.Alias`. Install `busctl` for this action. |
| Sound → Applications → output beneath a playing app | [`@mesh/wpctl-audio-devices`](../../modules/backend/wpctl-audio-devices/module.json) | `exec.argv:wpctl` for `inspect` and `exec.argv:pw-metadata` for `target.object`. WirePlumber handles routing. Choose **Follow system default** to clear a selection. |

## Service providers

| Module | Kind | Entrypoint | Interface/integration |
| --- | --- | --- | --- |
| `@mesh/pipewire-sounds` | backend | `src/main.luau` | Decides when desktop events make a sound and plays the sound theme's cues through PipeWire. It observes notifications, power, devices, recordings, the lock screen, volume, brightness and windows, so no surface plays event sounds itself. Notifications, alerts and devices are on by default; session, volume and window sounds are off. See [13 — Sounds](../spec/13-sounds.md). |
| `@mesh/pipewire-audio` | backend | `src/main.luau` | `mesh.audio` through native PipeWire events and control tools. Reports `unavailable` through `mesh.diagnostics` when PipeWire does not answer and `degraded` without a live monitor, which it keeps trying to start (1 s to 60 s apart), so live updates return after PipeWire restarts. |
| `@mesh/pulseaudio-audio` | backend | `src/main.luau` | `mesh.audio` through PulseAudio tools |
| `@mesh/modern-insights` | backend | `src/main.luau` | `mesh.insights` from a local Python sampler: app durations, 49 days of daily screen time and workspace commits, response counts and timed lyrics. Off until its `enabled` setting is set; `spotify_lyrics` is a separate opt-in. Changing either setting restarts or stops the sampler |
| `@mesh/coinbase-quotes` | backend | `src/main.luau` | `mesh.quotes` from keyless Coinbase Exchange hourly candles, with Kraken as fallback: one instrument (`instrument`, default `BTC-USD`), its change and samples over the last 24 hours. Off until its `enabled` setting is set; fetches only while a component reads it, every `interval_minutes`, with retries backing off from 30 s to 30 min and the last good quote kept as `stale` |
| `@mesh/backlight-brightness` | backend | `src/main.luau` | `mesh.brightness` through `brightnessctl`; level changes arrive through a `fs.watch` of the backlight's `actual_brightness`. Without a display backlight it reports unavailable and checks once a minute; a backlight that disappears is watched again when it returns |
| `@mesh/upower-power` | backend | `src/main.luau` | System battery state from UPower, excluding peripheral batteries. UPower signals drive it, with a check every minute |
| `@mesh/hyprland-wm` | backend | `src/main.luau` | Hyprland shell/window-manager integration. Publishes workspaces, the active window and, with `net.socket`, the window list. Without a Hyprland instance signature it starts no `hyprctl` and does not poll; ext-workspace records alone update it |
| `@mesh/device-info` | backend | `src/main.luau` | Linux device information for system/settings surfaces. Static computer renaming through systemd-hostnamed requires [two opt-in grants](../configuration/overview.md#computer-name). |
| `@mesh/mpris-media` | backend | `src/main.luau` | `mesh.media` through `playerctl`, with per-instance playback controls, cached cover art and fallback to a remaining player when the selected player closes |
| `@mesh/open-meteo-weather` | backend | `src/main.luau` | `mesh.weather` from Open-Meteo, located by settings or IP. Current observations require both measured and apparent temperatures. Incomplete responses leave the last successful observation and its timestamp intact. It starts without waiting for the network: a forecast stored less than an hour ago is published at once and refetched when the interval says so. Hourly points require a reported temperature and timestamp. Publishes `mesh.weather` 1.1 `daily` rows for the next seven local days; a day without both extremes is left out. |
| `@mesh/networkmanager-network` | backend | `src/main.luau` | `mesh.network` read over NetworkManager D-Bus and controlled through `nmcli`. A connection attempt may take as long as `nmcli` waits (90 s) |
| `@mesh/hyprland-apps` | backend | `src/main.luau` | `mesh.apps`: desktop entries joined with Hyprland clients, including pinned status in the installed app list. Window events that arrive together cause one re-read. The desktop directories are listed again when an unindexed application opens a window and every five minutes, and re-indexed only if that listing changed. Activation uses the latest accepted window list. A failed window query keeps the published list and retries after 1 s; three consecutive failures report Hyprland unavailable. Without a Hyprland instance signature it lists installed apps only and does not poll |
| `@mesh/wf-recorder` | backend | `src/main.luau` | `mesh.recorder` through `wf-recorder`. Each attempt reserves a unique `Recordings/recording-XXXXXXXX/` folder in the videos directory and writes `recording.mp4`; pausing ends a part and stopping joins the parts with `ffmpeg` without re-encoding there. With optional `process.observe:wf-recorder`, a 30 s PID snapshot discovers external starts and a pidfd watches for exit. Otherwise the provider checks `pgrep` every 30 s. |
| `@mesh/systemd-session` | backend | `src/main.luau` | `mesh.session` suspend, power off and reboot through `systemctl`, and log out through `loginctl` |
| `@mesh/status-notifier-tray` | backend | `src/main.luau` | `mesh.tray`: StatusNotifier watcher/host, item state and controls |
| `@mesh/freedesktop-notifications` | backend | `src/main.luau` | `mesh.notifications`: owns `org.freedesktop.Notifications` through `mesh.dbus_serve`. The Glass notification center can pause ordinary popups for 15 minutes or one hour and shows the local resume time. The 1.2 `PopupShown` event identifies a new popup and whether it should be silent. Replacing an existing notification updates it in place. Version 1.5 publishes application grouping, the popup limit and [preview privacy](../spec/08-settings.md#notification-delivery-and-privacy). |
| `@mesh/proc-system` | backend | `src/main.luau` | `mesh.system` 1.5 from `/proc`, hwmon, DRM sysfs and `df`, including swap capacity and usage, and root filesystem space available to unprivileged applications. Graphics readings come from the busiest adapter whose driver reports `gpu_busy_percent` (amdgpu); runtime-suspended adapters are not read, and the fields are absent on other drivers. Transfer rates sum changes on non-loopback interfaces present in consecutive samples |
| `@mesh/cava-visualizer` | backend | `src/main.luau` | `mesh.visualizer` spectrum bars from `cava`. Set `wide_spectrum` in the provider namespace for 138 bands. The default is 24. |
| `@mesh/wallpaper-directory` | backend | `src/main.luau` | `mesh.wallpapers` lists Prism Ribbon first when bundled, followed by images in the configured folder. Settings → Appearance shows six choices at a time with **Show more**. The ribbon remains available without the folder. ImageMagick produces thumbnails and 16:9 panoramas. Finished previews publish eight at a time and are remembered in provider storage; with the optional existence-check grant a restart verifies them in one process per hundred images instead of two per image. Transient listing failures keep the last list and retry after 5 s. Refresh and polling detect source edits, keep the last successful previews while replacements load, and retry failed conversions; polling gives up after three failures until the file changes or a refresh |
| `@mesh/local-tasks` | backend | `src/main.luau` | `mesh.tasks` from the provider's own storage: up to 500 tasks with a title, done state and optional `YYYY-MM-DD` due date; `add`, `toggle`, `remove`, `rename`, `set_due` and `clear_done`. Nothing leaves the machine |
| `@mesh/ics-calendar` | backend | `src/main.luau` | `mesh.calendar` from the `.ics` files of one directory (setting `directory`, default `mesh/calendars` under the XDG data directory; `days_ahead`, default 30). Reads `VEVENT` start, end or duration, summary, location, `STATUS:CANCELLED`, `EXDATE` and `RDATE`; repeats daily, weekly, monthly and yearly with `INTERVAL`, `COUNT`, `UNTIL`, `WKST`, `BYMONTH`, `BYMONTHDAY`, `BYDAY` and `BYSETPOS`. Other rule parts publish only the first occurrence. `RECURRENCE-ID` events replace the occurrence they name; a change to all later occurrences (`RANGE=THISANDFUTURE`) ends the series there. A `TZID` is resolved from the `VTIMEZONE` in the same file; without a usable one the event is listed as all-day on its written date with the written time and zone in its title. Reads the first 32 files; when they hold more than 64 KB together nothing is published and a warning is logged. Re-reads changed files once a minute while a component uses it; no network |
| `@mesh/xdg-places` | backend | `src/main.luau` | `mesh.places` from `user-dirs.dirs` (under `$XDG_CONFIG_HOME`, read only): the home directory and the Desktop, Documents, Download, Music, Pictures, Videos, Public and Templates directories that exist, then up to 48 shortcuts of the user's own to a folder or file, kept in the provider's storage. `add` takes an absolute path or one starting with `~` and refuses `..` segments, control characters, paths that do not exist and duplicates; `rename` and `remove` act on the user's shortcuts only. Nothing is polled: `refresh` re-reads the directories and re-checks every path. `open` takes a published id, checks the path still exists and starts `xdg-open` detached from the shell. That is the provider's one optional grant; without it the list still works and `open` returns `open_not_permitted` (`open_unavailable` when `xdg-open` is not installed) and `can_open` turns false |
| `@mesh/hyprland-keybinds` | backend | `mesh.wm-keybinds` provider: described `hl.bind` calls from the Hyprland Lua config, grouped by `--##! Section` comments; the three config files are read in-process and watched with `mesh.watch_path` (no `sh`/`cat`), re-armed by a 60 s poll after an atomic-replace save or for a file that did not exist yet |
| `@mesh/wl-clipboard-history` | backend | `src/main.luau` | `mesh.clipboard` through wl-clipboard. A `wl-paste --type text --watch` stream runs a fixed script per clipboard change; the provider keeps the last 25 distinct text copies (2,048 bytes each, longer ones marked `truncated`) in memory only, so nothing is written to disk and the history ends with the provider. Copies flagged by a password manager (`CLIPBOARD_STATE=sensitive` or the `x-kde-passwordManagerHint` type) and non-text or whitespace-only copies are skipped. `copy` hands the entry to `wl-copy` through a pipe. `expire_minutes` forgets copies after that time (0, the default, keeps them). The watcher restarts 10 s after it exits, or up to 5 minutes later if it keeps exiting at once. Needs the compositor's data-control protocol |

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
| `@mesh/places-interface` | interface | `mesh.places` contract: `places`, each `{ id, label, path, kind ("folder" or "file"), role, custom, present }`, where `role` is `home`, `desktop`, `documents`, `download`, `music`, `pictures`, `videos`, `publicshare`, `templates` or empty for the user's own shortcut, and `present` is false for a shortcut whose target is gone; `can_open`; `open(id)`, `add(path, label)`, `rename(id, label)`, `remove(id)`, `refresh()`. Reading needs `service.places.read`, changing the list `service.places.control` (both standard) and opening `service.places.open` (elevated) |
| `@mesh/wm-keybinds-interface` | interface | `mesh.wm-keybinds` compositor keybind contract: sections of described binds |
| `@mesh/recorder-interface` | interface | `mesh.recorder` screen-recording contract: start, stop, pause, microphone and recent recordings |
| `@mesh/clipboard-interface` | interface | `mesh.clipboard` clipboard-history contract: recent text entries newest first, `copy`, `remove`, `clear` and `set_paused`; reading and control are both elevated capabilities |
| `@mesh/session-interface` | interface | `mesh.session` suspend, log-out, power-off and reboot contract |
| `@mesh/insights-interface` | interface | `mesh.insights` 2.0: app durations by period (`usage`), typed `daily_seconds` and `commits` per local day ending on `history_day`, optional `responses`, and timed lyrics |
| `@mesh/quotes-interface` | interface | `mesh.quotes` market quotes: `status` (`off`, `loading`, `ready`, `stale`, `offline`, `error`) with an optional `error` reason, and `quotes` carrying instrument, price, currency and as-of time, plus optional name, change, window, samples and source; `refresh` |
| `@glass/liquid-theme` | theme | Quiet frosted glass tinted by the wallpaper, a fine light rim, a shallow `circle` bezel, 16 px cards, white text and blue accents. Tunes `@glass/material`. |
| `@glass/glossy-theme` | theme | Glossy glass: blurred, bubble-like translucent pills with a narrow `squircle` lens edge, neutral tints and blue accents. Tunes `@glass/material`. |
| `@themes/neon-signal` | theme | Cyberpunk palette with near-black surfaces, cyan focus and red indicators. Overrides Launchpad, Glass settings and compact control tokens. |
| `@modern/ink` | theme | Near-black panels, graphite insets, crisp white type and blue selection; the Dark Modern theme (`modules/themes/dark-modern`) |
| `@themes/midnight` | theme | Midnight blue windows with cobalt edges, lavender text and a soft blue halo |
| `@aero/theme` | theme | Frutiger Aero palette: frosted-white glass, sky and aqua blues, grass-green accents, Noto Sans; light (default) and dark modes; tunes `@glass/material` |
| `@glass/vitrum` | theme | Vitrum palette, after the niri glass shell: lit-from-within glass tinted by a violet accent with a mint second hue, rounded parts, Inter; dark (default) and light modes; tunes `@glass/material` |
| `@prism/theme` | theme | Graphite surfaces, pearl text, blue accents and a bundled spectral ribbon wallpaper |
| `@nocturne/theme` | theme | Nocturne palette on Material surfaces: deep violet tonal surfaces, mint second hue, orange tertiary, generous rounding, Inter; dark only |
| `@paper/theme` | theme | Paper palette on Material surfaces: warm cream, ink text, deep green accent, hairline borders, Fraunces brand face; light only |
| `@tapedeck/theme` | theme | Tapedeck palette: grey chrome, navy accent, square corners, black outlines, hard offset shadows and a bevel on glass pills; IBM Plex Mono; light only |
| `@bubblegum/theme` | theme | Light theme with pastel pink and lavender fills, raspberry, violet and teal accents, plum outlines, hard offset shadows, large radii, Fredoka and Nunito |
| `@zenith/theme` | theme | Zenith palette, after the Caelestia Quickshell shell: Material 3 tonal surfaces from a periwinkle seed with an orchid third hue, Rubik, 12–25 px rounding, springy drawer motion; dark (default) and light modes; tunes `@glass/material` to solid surfaces |
| `@themes/onyx` | theme | Onyx palette on Material surfaces, after the DynamicShell Quickshell island: a pitch-black, slightly translucent island, magenta, orchid and coral accents, 13 px `--window-*` rounding; dark (default) and light modes |
| `@amber/theme` | theme | Amber terminal: amber phosphor on a dark tube, square corners, UbuntuMono, inverse-video selection and stepped instant motion |
| `@frost/theme` | theme | Cool glass late-2000s look: pale translucent title surfaces, cool white pages, sky-blue and teal accents, softly rounded controls and blurred window frames; light mode only |
| `@xp/theme` | theme | Windows XP in seven schemes: Luna, Homestead (olive), Metallic (silver), Royale, Royale Noir, Zune and Embedded. Beige dialogs, glossy buttons with an orange hover glow, block progress bars, wedge sliders, and a title bar skin for [Hyprland windows](../guides/compositor-integration.md#title-bars). Artwork from the [B00merang Project](https://github.com/B00merang-Project/Windows-XP), GPL-3.0; light mode only |
| `@prompt/theme` | theme | Text mode: sixteen colours, square corners, monospace type, hard one-cell shadows and no motion; light mode is a blue screen with grey dialog boxes, dark mode grey on black |
| `@phosphor/theme` | theme | Green phosphor instrument panel: black-green glass, round controls, Space Mono, cyan second trace and slow phosphor-decay motion |
| `@mesh/accessibility-interface` | interface | `module.json` | `mesh.accessibility` reports desktop accessibility support and the screen reader preference. `set_enabled` controls support. |
| `@mesh/atspi-accessibility` | backend | `src/main.luau` | Watches and sets the session’s AT-SPI accessibility switch. [Settings → Accessibility](../spec/09-accessibility.md) also offers to launch Orca when installed. |
| `@mesh/display-interface`, `@mesh/input-interface`, `@mesh/power-profile-interface`, `@mesh/time-interface`, `@mesh/bluetooth-interface`, `@mesh/idle-interface` | interface | `module.json` | `mesh.display` (outputs, scale, orientation via `set_transform` with transforms 0–7, HDR, adaptive sync, night light), `mesh.input` (pointer, touchpad, cursor, [keyboard layouts and switching shortcuts](../spec/10-keyboard.md#41-desktop-keyboard-layouts)), `mesh.power-profile`, `mesh.time` (time zone, NTP), `mesh.bluetooth`, `mesh.idle` (caffeine, idle timers, lock policy) |
| `@mesh/hyprland-display`, `@mesh/hyprland-input` | backend | `src/main.luau` | Hyprland providers over `hyprctl eval` and `hyprsunset` (started for night light when none runs, ending with the shell); input options are read from Hyprland's request socket (`getoption` through `hyprctl` only without it); the night-light temperature is taken from the hyprsunset MESH started and read through `hyprctl` only for one it did not (at most every 5 minutes at idle, at once after an event or command); changes are runtime-only, so the last values (including each output's transform) persist in `self.storage` and are re-applied at start. Every monitor rule restates the output's transform; `set_transform` keeps the output's top-left corner and pushes aside any output its new logical box overlaps, in one eval, while `set_layout` entries may carry `transform` (and omit `x`/`y`) and are refused if they overlap. The provider stores `mesh.display` profiles in `profiles`. `save_profile(name, primary)` captures every connected output's mode, position, scale, transform and HDR plus global adaptive sync; `apply_profile(name)` and `apply_config(outputs, adaptive_sync)` apply them in one eval, pair exact connector and description first, use a unique nonempty hardware description for moved outputs, skip disconnected or ambiguous entries and refuse overlaps; state exposes `profiles` (with `matches_connected` and the resolved `primary` connector) and `active_profile`. A profile with `auto` set is applied when the connected monitors change to exactly its set. Version 1.5 adds `preview_change` and `finish_preview`. A pending preview survives closing Settings and returns to the previous configuration on timeout or a same-session provider restart. Without a Hyprland instance signature they report unavailable and neither poll nor spawn `hyprctl` |
| `@mesh/power-profiles-daemon`, `@mesh/timedatectl-time`, `@mesh/bluetoothctl-bluetooth` | backend | `src/main.luau` | power-profiles-daemon properties over D-Bus, `timedatectl` and BlueZ `bluetoothctl` providers (with the optional BlueZ `dbus.read` grants, Bluetooth state is read over D-Bus instead of by one process per device); power profiles and Bluetooth refresh on D-Bus signals. Pairing and connecting may take up to 70 s |
| `@mesh/default-apps-interface`, `@mesh/autostart-interface` | interface | `module.json` | `mesh.default-apps`: `categories`, each with its first MIME type or URL scheme, the `current` desktop entry id and the `candidates` that can handle it; `set_default(category, app)` and `refresh()`. `mesh.autostart`: `entries` with `id`, `name`, `command`, `icon`, `enabled` and `removable`; `add(app)`, `remove(id)`, `set_enabled(id, enabled)` and `refresh()`. Reading is standard, changing is elevated |
| `@mesh/xdg-default-apps` | backend | `src/main.luau` | `mesh.default-apps` from installed desktop entries and the XDG association files, with `xdg-mime` for what they leave open and for changes. A handler is an entry that declares the category's first type; terminals are entries in the `TerminalEmulator` category and the choice is stored as the `x-scheme-handler/terminal` association. `set_default` runs `xdg-mime default` for every type of the category the entry declares. Reads only for consumers and on `refresh`; it does not poll |
| `@mesh/xdg-autostart` | backend | `src/main.luau` | `mesh.autostart` from `$XDG_CONFIG_HOME/autostart` and each `$XDG_CONFIG_DIRS/autostart`. An entry is off when it has `Hidden=true` or `X-GNOME-Autostart-enabled=false`; switching writes both keys, to a user copy when the entry is a system one, so only entries without a system file are removable. `add` copies an installed application's desktop entry. Files are written by one fixed shell script that takes an action and a file name without directories, and holds no glob because a shell grant may contain no `*`. Reads only for consumers and on `refresh`; it does not poll |
| `@mesh/compositor-interface` | interface | `module.json` | `mesh.compositor`: whether MESH manages compositor configuration, which parts, the window look and typed window rules in effect, the shell binds, missing plugins and the generated file's state; methods `apply`, `install_include` |
| `@mesh/hyprland-config` | backend | `src/main.luau` | Off by default; every shipped shell turns it on (window look only; `@glass/desktop` adds keybinds and glass). Writes `~/.config/hypr/mesh/generated.lua` (binds to `mesh-shell` actions, window colors and decoration from the theme's `--window-*` tokens with the user's `window` values over them, animations and rendering) and applies it with `hyprctl eval`; regenerates on theme, profile and settings changes. Hyprland keeps it across reloads only after `install_include` appends one loader line to `hyprland.lua`. See the [compositor integration guide](../guides/compositor-integration.md) |
| `@mesh/hypridle-idle` | backend | `src/main.luau` | Runs a MESH-owned hypridle while "Let MESH manage idle" is on. If a timer changes during a config write, the daemon starts with the latest settings. Turn off any other hypridle first. Caffeine uses [Wayland idle inhibition](backend-events.md#idle-inhibition) and remembers the choice across MESH restarts within the same Wayland session. Other compositors can use the `systemd-inhibit` fallback |
| `@mesh/network-details-interface`, `@mesh/hardware-interface`, `@mesh/audio-devices-interface` | interface | `module.json` | `mesh.network-details` (connection details, scan results, saved networks, IPv4, DNS, metering, VPN, hotspot), `mesh.hardware` (model, processor, memory, graphics, disks), `mesh.audio-devices` (outputs, inputs and per-application stream routing) |
| `@mesh/nmcli-network-details`, `@mesh/sysfs-hardware`, `@mesh/wpctl-audio-devices` | backend | `src/main.luau` | Network details reads NetworkManager’s cached access points over D-Bus (falling back to `nmcli`) and requests a Wi-Fi scan on explicit refresh; access-point strength, last-scan and bitrate changes re-read only the scan list. While NetworkManager does not answer, `available` is false and the lists are empty. A connection attempt may take as long as `nmcli` waits (90 s). Wi-Fi and hotspot passphrases go to `nmcli` through its input, which needs the optional `exec.stdin` grants; the hotspot is a profile named "MESH Hotspot". Hardware reads `/sys`, `/proc`, `df` and `lspci`; a mount that cannot be read does not hide the others. Audio devices uses `wpctl`. The output mixer omits monitor listeners and capture-only streams so application playback controls leave microphone recording levels alone. Without PipeWire, retries back off from 3 s to 60 s. |
| `@mesh/audio` | library | Audio presentation model, `require("@mesh/audio/model")`: `volume()` gives the default output as `available`, `percent`, `level`, `muted`, `state`, `icon` and `text`; `set`, `nudge`, `step`, `raise`, `lower`, `set_muted` and `toggle_mute` act on it and do nothing without a service. The consumer declares `mesh.audio` and its capabilities; a view writes `volume = computed(audio.volume)` |
| `@mesh/brightness` | library | Brightness presentation model, `require("@mesh/brightness/model")`: `level()` gives the display backlight as `available`, `percent`, `state`, `icon` and `text`; `set`, `nudge` and `step` act on it and do nothing without a service |
| `@mesh/power` | library | Power presentation model, `require("@mesh/power/model")`: `battery()` gives `available`, `present` (false for a desktop on mains), `percent`, `charging`, `low`, `critical`, `state`, `icon`, `text`, `minutes` (to full while charging, to empty otherwise), `watts` and `health`; `LOW_PERCENT` and `CRITICAL_PERCENT` are the thresholds |
| `@mesh/bluetooth` | library | Bluetooth presentation model, `require("@mesh/bluetooth/model")`: `status()` gives the adapter as `available`, `powered`, `scanning`, `state`, `icon`, `connected` (how many devices) and `device` (the first connected device's name); `devices()` lists paired then nearby devices once each as `id`, `name` (the address when unnamed), `kind`, `icon`, `paired`, `connected`, `state` and `battery`; `set_enabled`, `toggle`, `scan` and `toggle_connection` act on it and do nothing without a service. `status().can_rename_device` gates `set_device_name(id, name)` |
| `@mesh/presets` | library | Desktop preset names and layout descriptions, `require("@mesh/presets/model")`, shared by the preset switcher and Settings |
| `@mesh/clock` | library | Clock presentation model, `require("@mesh/clock/model")`: `parts(now)` turns an `os.time()` value (the current time when omitted) into plain data in the shell's one hour cycle, `mesh.locale.hour_cycle()` — `h12`, `hour`, `hour24`, `minute`, `second`, the zero-padded `hh`, `mm`, `ss` and their six `digits` for flap and segment displays, `period` (`AM`/`PM`, empty in the 24-hour cycle), `day_part`, the date numbers `year`, `month`, `day`, `weekday`, `yearday`, `days_in_year`, the zero-padded `dd` and `mo`, and the locale's `time`, `weekday_name`, `weekday_short`, `month_name` and `month_short`; `day_part(hour24)` names the part of the day. Each view supplies its own ticker. |
| `@mesh/clock/calendar` | library | `day(now)` and `noon(year, month, day)` produce local noon. `first(now, shift)` selects a month and `title(first)` formats its heading. `weekdays(start?)`, `cells(now, first, start?)` and `weeks(now, first, start?, compact?)` use [the chosen first weekday](../spec/07-i18n.md) unless given an explicit start. Heading `weekday` uses Monday = 1. Cells carry a local timestamp, day number, full date label, weekend, month and today flags. Compact weeks omit a sixth row containing only adjacent dates. These functions need only `locale.read`. |
| `@mesh/network` | library | Network presentation model, `require("@mesh/network/model")`: `status()` gives the primary connection as `available`, `connected`, `kind` (`wifi`, `ethernet` or `none`), `state` (`unavailable`, `offline`, `ethernet` or `wifi`), `limited` (connected without full connectivity), `wifi_enabled`, `ssid`, `interface`, `name` (the SSID on Wi-Fi, the device on a wire), `strength` (whole 0..100, 0 off Wi-Fi) and `icon`; `networks()` lists the scanned Wi-Fi networks as `id`, `ssid`, `strength`, `secured`, `connected` and `icon`; `strength(value)` and `icon(strength)` are the rounding and the signal ladder (excellent from 66, ok from 33, weak below); `set_wifi_enabled`, `toggle_wifi`, `scan` and `connect` act on it and do nothing without a service |
| `@mesh/media` | library | Media presentation model, `require("@mesh/media/model")`: `now_playing(now)` gives the controlled player's track as `available`, `has_track` (a titled track), `playing`, `state` (`unavailable`, `playing`, `paused` or `stopped`), `title`, `artist`, `album`, `art` (cover path), `player`, `position` and `length` in seconds, `progress` (0..1, 0 when the length is unknown) and `icon` (the play/pause control's glyph); `position(now)` is the published position advanced by the time since it was sampled while playing, for a view's own ticker; `duration(seconds)` formats `3:07` or `1:02:45`; `toggle`, `next`, `previous` and `seek` act on the player and do nothing without a service; `seeker()` returns the state of one seek control (`begin()`, `preview(value)`, `commit(value)`, `position(now)`, `next_sample_ms(position, now)`): after `commit` the slider advances from the new position and follows the player's landing. For five seconds it filters late samples from the old position and recent superseded seeks, even after an acknowledgement. Switching tracks or players resets the control |
| `@mesh/theme-catalog` | library | Theme state reader, `require("@mesh/theme-catalog/model")`. `themes(theme, onready)` returns the installed themes, or `nil` while it reads missing fields from `mesh.theme` details. Only the current request calls `onready`. `read_state(theme, revision)` reads one complete state and restarts if the revision changes during the read. |
| `@mesh/workspaces` | library | Window-manager presentation model, `require("@mesh/workspaces/model")`: `status()` gives `available`, `state`, `active`, `count` and `occupied`; `list(opts)` returns normalized workspace entries (`id`, `name`, `label`, `slot`, `windows`, `occupied`, `active`, `focused`, `visible`, `urgent`, `output`, `index`) with optional `min_slots`/`max_slots` padding; `window(opts)` summarizes the focused window (`available`, `focused`, `title`, `text` with optional UTF-8 `max_chars` truncation and `fallback`, `app_id`, `class`, `app`); `focus(id)` switches workspaces and does nothing without a service |
| `@mesh/system` | library | System presentation model, `require("@mesh/system/model")`: focused readers `cpu()`, `memory()`, `disk()`, `gpu()`, `network(opts)` and `uptime()`, plus `snapshot(opts)` composing all six; formatting helpers `percent`, `ratio`, `bytes`, `rate` (binary, decimal or bit rates) and `uptime_parts` |
| `@mesh/weather` | library | Weather presentation model, `require("@mesh/weather/model")`: `current()` gives `available`, `state`, `location`, `condition`, `is_day`, `unit`, `temperature`, `feels_like`, optional `high`/`low`/`humidity`/`wind_speed`/`sunrise`/`sunset`/`uv_max`, `updated_at`, preformatted `*_text`/`*_short` strings and `icon`; `hourly(limit)` and `daily(limit)` normalize forecast rows; `icon(condition, is_day)` and `degrees(value, unit)` are the icon lookup and degree formatter; `refresh()` triggers a provider fetch and does nothing without a service |
| `@mesh/tasks` | library | Task list model, `require("@mesh/tasks/model")`: `list(now)` gives the tasks with `overdue`, and `open` and `done` counts; `date_parts(due)` and `date_after(now, days)` handle due dates; `add`, `toggle`, `remove`, `rename`, `set_due` and `clear_done` call the service when it is available |
| `@mesh/calendar` | library | Calendar model, `require("@mesh/calendar/model")`: `upcoming(now, limit)` gives unfinished events in start order with their local `day` and `days_away`; `busy_days()` is the set of local days holding an event; `day_of(instant)`; `refresh()` |
| `@mesh/notifications` | library | Notifications presentation model, `require("@mesh/notifications/model")`: `status()` gives `available`, `dnd`, `dnd_until`, `count`, `popup_count`, `count_text` (capped at `"99+"`), `has_unread`, `has_critical`, `state` and `icon`; `list(opts)` returns normalized notifications (`popup_only`, `preview`, `limit`, `max_actions`). Banner callers set `popup_only` or `preview` for policy-aware redaction. `app_label(item, fallback)` includes group position and `lock_preview()` returns the allowed count and title; `on_popup_shown(cb)` subscribes to `PopupShown` events; `set_dnd`, `toggle_dnd`, `dismiss`, `invoke`, `hide_popup`, `clear` and `snooze(minutes)` act on the service and do nothing while unavailable |
| `@mesh/drawing` | library | Luau path helpers and drawing command validation for `@widgets/drawing-canvas` |
| `@glass/material` | library | Shared surface gradients, translucent fills, text, accents, rims, hovers, shadows and `--glass-backdrop-{pill,card,dock,panel,flare,lens}` blur/refraction materials, plus strip, menu, tile, range-bar, clock-hand and today-accent roles; defaults derive from any theme, with Liquid Glass and Frutiger Aero tuning them |
| `@amber/crt-material` | library | Shared cathode-ray display roles (`--crt-bezel`, `--crt-screen`, `--crt-phosphor`, `--crt-halo`, `--crt-scanline`, `--crt-vignette` and related); the amber-crt and phosphor themes tune them |
| `@mesh/shell-ui-interface` | interface | Named UI extension-point contracts a host surface renders foreign module UI into |
| `@mesh/icons-default` | icon-pack | Default semantic icon mappings |
| `@mesh/icons-material-symbols` | icon-pack | Material Symbols font and codepoint mappings |

## Compositions

A shell composition (`mesh.kind: "composition"`) selects desktop components,
placement and defaults. Set `mesh.host` in the root `config/module.json`
to choose the machine services shared by all profiles. The shipped
`@mesh/host-hyprland` preset selects Hyprland, PipeWire and NetworkManager
backends. A custom preset can extend it and override a provider, for example
`"compose": { "providers": { "mesh.audio": "@local/audio" } }`. Keep host
presets limited to providers and background services.

For a single profile, set its `providers` map to override a binding or put
a service ID in `removeBackgroundServices` to skip an inherited background
service. Use `removeProviders` for an inherited interface binding. A required
consumer can still bring in a sole compatible provider.

Shell authors can set `mesh.compose.defaultHost` for roots that omit
`mesh.host`. On that composition, use `mesh.uses.optionalInterfaces` to
request a shell-specific service when exactly one compatible provider is
installed. These fields require `mesh.minRuntime` 5. See
[module-system §5](../spec/01-module-system.md#machine-host-presets).

| Module | Kind | Contribution |
| --- | --- | --- |
| `@aero/desktop` | composition | Blue glass taskbar and meadow desktop. |
| `@wayhorn/desktop` | composition | Aurora ribbons, analog gadget and graphite taskbar. |
| `@glass/chooser` | composition | Choose a shell from a glass panel. |
| `@cyberpunk/desktop` | composition | Signal trace and numbered command deck. |
| `@bnsplit/desktop` | composition | Edge bar and corner timestamp. |
| `@blackbox/desktop` | composition | Bevelled toolbar and desktop utilities. |
| `@macshell/desktop` | composition | Mountain glass menu, calendar and music dock. |
| `@anserin/desktop` | composition | Twin orbital panels and a floating player. |
| `@rammi/desktop` | composition | Paper telemetry and mechanical illustration. |
| `@drift/desktop` | composition | Expanding media capsule and floating dock. |
| `@eidos/desktop` | composition | Switch between notch, island and full bar. |
| `@pocket/dots` | composition | Pixel clock and wallpaper reveal. |
| `@prism/desktop` | composition | Prism shelf, wallpaper and Settings. Activate with `mesh-shell profile use prism`. Click the shelf clock for media, connectivity, display, sound and session controls. |
| `@halo/desktop` | composition | The orb opens the wheel and the launcher shortcut opens the app grid |
| `@mesh/minimal` | composition | `mesh-shell profile use minimal` opens the desktop with a top capsule. Click it for vertical levels, quick toggles, notifications and a wallpaper strip. Use the wheel or arrow keys to adjust either level. Browse thumbnails with Left and Right, press Enter to apply and Up to return to the wallpaper button. |
| `@lickintosh/desktop` | composition | `mesh-shell profile use lickintosh` pairs fixed weather and calendar cards with a right-side control center. |
| `@forest/desktop` | composition | `mesh-shell profile use forest` uses `@forest/theme`, the split media bar, `@compact/controls` grown from the bar’s clock (`over_bar`), `@prompt/island`, the lock screen’s `forest` prop and Settings’ `start_on_appearance` layout. The bar shows the keyboard layout (click for the next one) and the network; its volume opens `@widgets/audio-flyout`, its track title the dashboard, its lamp the recorder strip. Settings is in the dashboard; presets are under Settings › Desktop presets. The lock screen shows the login name, clock, a centred password prompt, the keyboard layout, Caps Lock, processor, memory and battery. |
| `@vector/desktop` | composition | Run `mesh-shell profile use vector` for the fixed midnight desktop, angular app picker, clock, spectrum and Glass dock. Return with `mesh-shell profile use glass`. |
| `@modern/desktop` | composition | Dark Modern desktop with an expanding media bezel, activity cards and music lock screen. Activate with `mesh-shell profile use dark-modern`. |
| `@glass/desktop` | composition | Liquid-glass desktop: glass bar, desktop cards, dock, notification toasts, dashboard and wallpaper carousel; recommends the liquid glass theme |
| `@zenith/desktop` | composition | Zenith frame, left bar, top dashboard drawer, right session and level drawers, notification toasts, wallpaper and Settings; recommends the Zenith theme. Activate with `mesh-shell profile use zenith`. |
| `@amber/desktop` | composition | Amber terminal tube, status line and command line, and Settings; recommends the Amber CRT theme |
| `@frost/desktop` | composition | Frost taskbar with its start menu, aurora desktop with gadgets, notifications, Settings, keyboard shortcuts and the lock screen; recommends the Frost theme (`paired`) |
| `@xp/desktop` | composition | Windows XP taskbar, Start menu, desktop and Turn Off Computer dialog with notifications, Settings, keyboard shortcuts and the lock screen; recommends the Windows XP themes and turns on title bars for Hyprland windows |
| `@prompt/desktop` | composition | Prompt text-mode screen, status line and command line, notifications, Settings and the lock screen; recommends the Prompt theme (`paired`) |
| `@phosphor/desktop` | composition | Phosphor instrument rail, radar and oscilloscope desktop, instrument lab drawer and Settings; recommends the Phosphor theme |
| `@island/desktop` | composition | The dynamic island over the theme-coloured `@glass/wallpaper`, with Settings, the inspector, keybind help and the lock screen; recommends the Onyx theme. Activate with `mesh-shell profile use island`. |
| `@mesh/desk` | composition | The default desktop: a top navigation bar (app launcher, preset switcher, workspaces; brightness, volume, notifications, theme, battery and settings) over the theme-coloured `@glass/wallpaper`, notification toasts and a settings window, bound to the PipeWire and backlight providers |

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
sets `--launcher-*` on `@launcher/launchpad`, `--glass-settings-*` on
`@glass/material` and `--console-*` on `@compact/controls` for the
Forest control layout. Themes can override these colours, radii and shadows
without changing actions, keyboard navigation or placement.

Aero and Wayhorn select the `edition` prop on both Frost surfaces.
Aero uses the [Windows XP Bliss bitmap](https://github.com/bartekl1/windows-ui-assets/blob/main/Wallpapers/Windows%20XP/Desktop/Bliss.bmp) saved losslessly as `~/Pictures/Wallpapers/Bliss.png` on this machine. All three Frost editions honor the profile wallpaper. With no wallpaper Aero uses solid blue and the other editions draw their ribbons.
MacShell sets `mountain` on the Lickintosh weather and calendar widgets.
Anserin uses local network, system and playback data. The right panel has
no agent connection. Glass Chooser switches the active MESH profile.
Pocket Dots draws a temporary outline of the selected wallpaper before
revealing its colours. Photo profiles use local files in
`~/Pictures/Wallpapers` and can be customized through the wallpaper picker.

## Full index

Descriptions come from the manifests. Placement is `surface` when a UI module
declares `mesh.surface`.

<!-- module-index:begin (generated by tools/module-index; do not edit) -->

### UI modules (121)

| Module | Placement | Description |
| --- | --- | --- |
| [`@amber/console`](../../modules/frontend/amber-console) | surface | The amber terminal's command line along the bottom of the tube: type an application name or a command (HELP, APPS, WS, VOL, MUTE, PLAY, SETUP, TIME), with function keys for help, applications, settings, shell profiles and power, above the moulded bezel nameplate. |
| [`@amber/status`](../../modules/frontend/amber-status) | surface | The amber terminal's status line along the top of the tube: workspaces in inverse video, the active window, processor, network and battery readouts, an unread message count, a volume meter whose cells set the level, and the clock. |
| [`@amber/tube`](../../modules/frontend/amber-tube) | surface | The amber terminal's tube and bezel, spanning the output beneath windows: a scanlined, vignetted CRT screen showing a glowing clock, a system monitor with box-drawing meters, running jobs, a message log and a tape-deck media player. |
| [`@atlas/bar`](../../modules/frontend/atlas-bar) | surface | Island, workspace and menu bar |
| [`@atlas/desktop`](../../modules/frontend/atlas-desktop) | surface | Desktop instruments and shortcuts |
| [`@bubblegum/cards`](../../modules/frontend/bubblegum-cards) | surface | Bubblegum desktop cards: a month calendar with upcoming events and a to-do list, in chunky outlined pastel cards. |
| [`@compact/bar`](../../modules/frontend/compact-bar) | surface | Compact shell status bar |
| [`@compact/controls`](../../modules/frontend/compact-controls) | surface | Compact control center |
| [`@cyanotype/sheet`](../../modules/frontend/cyanotype-sheet) | surface | A blueprint drawing sheet: a gridded cyanotype canvas inside a zoned drawing border, edge strips that keep windows inside the border, and a title block in the bottom-right corner that carries the clock, date, sheet (workspace) numbers, network, power and the drawing index, beside general notes for media and revisions and dimension-line meters. |
| [`@draftboard/table`](../../modules/frontend/draftboard-table) | surface | A drafting table desktop: a gridded green cutting mat with angle guides, a set square and a pencil; an acrylic day ruler along the top edge with hour ticks, a red time cursor and the launcher in the corner; a vertical ruler along the left edge with workspace tab stops, status readings and a tools drawer; a T-square whose blade carries media controls; and a pinned paper card for notifications and your own jotted notes. |
| [`@draftboard/workspace`](../../modules/frontend/draftboard-workspace) | embedded | A drafting sheet with a scale ruler, aspect fitter, baseline grid, print trim, pitch gauge and a whole-pixel column calculator. |
| [`@folio/footnotes`](../../modules/frontend/folio-footnotes) | surface | The Folio running footer: system status set as small-caps footnotes, workspaces as the spread's page numbers, and the index, settings and shell switcher at the outer margin. |
| [`@folio/spread`](../../modules/frontend/folio-spread) | surface | A two-page magazine spread painted as the desktop: a masthead clock across the top, the current track set as a pull quote on the left page, and a contents page of applications with letters to the editor on the right. |
| [`@frost/shell`](../../modules/frontend/frost-shell) | surface | A desktop inspired by late-2000s computers: a translucent glass taskbar with a round start button, large buttons for pinned and running applications and a notification area with a two-line clock; a glass start menu with application search, a user tile, system links and power buttons; and an aurora desktop with clock and system gadgets. |
| [`@glass/bar`](../../modules/frontend/glass-bar) | surface | Floating top bar of liquid-glass pills: launcher, clock, date, workspaces, now playing, weather, system tray and system status. |
| [`@glass/controls`](../../modules/frontend/glass-controls) | embedded | Reusable glass buttons whose hover, focus, pressed and disabled states are defined once. |
| [`@glass/dashboard`](../../modules/frontend/glass-dashboard) | surface | Liquid-glass dashboard overlay: system load, the current track with a live spectrum, notifications and weather. |
| [`@glass/dock`](../../modules/frontend/glass-dock) | surface | Bottom liquid-glass dock of pinned and running applications with a lift-on-hover animation. |
| [`@glass/notifications`](../../modules/frontend/glass-notifications) | surface | Notification banners with app groups, private previews, actions, dismissal and diagnostics. The stack opens from its placed edge. |
| [`@glass/power`](../../modules/frontend/glass-power) | surface | Hidden power panel on the right screen edge: hovering the middle of the edge slides out sleep, restart and power-off buttons. |
| [`@glass/selector`](../../modules/frontend/glass-selector) | surface | Keyboard shell chooser |
| [`@glass/wallpaper`](../../modules/frontend/glass-wallpaper) | surface | Full-output wallpaper matching the shell’s refraction source. If the selected image cannot load, the theme gradient and glows return. |
| [`@glass/wallpapers`](../../modules/frontend/glass-wallpapers) | surface | Liquid-glass wallpaper picker: a tilted carousel of your wallpapers with a colour strip; choosing one changes the backdrop every glass surface refracts. |
| [`@glass/widgets`](../../modules/frontend/glass-widgets) | surface | Desktop-layer liquid-glass widget board: freely placed media, weather, clock, computer stats and notes widgets with an edit mode and widget library. |
| [`@graphite/sketchbook`](../../modules/frontend/graphite-sketchbook) | surface | A pencil sketchbook desktop: a spiral-bound paper page with grain, sketched cards taped at slight angles (a hand-lettered clock, a month calendar with today circled, a record player for media, a scribbles card for notifications) beside a perspective study, and a margin column of doodled status: launcher, circled page (workspace) numbers, time, Wi-Fi, volume, battery and notifications. |
| [`@halo/orb`](../../modules/frontend/halo-orb) | surface | Always-visible pill with the time and date, an orb that opens the radial launcher, volume, brightness and do-not-disturb controls, a Settings button and the shell switcher. |
| [`@island/dynamic-island`](../../modules/frontend/dynamic-island) | surface | A dynamic island at the top of the screen: a black pill with a status face, faces for media and notifications, live activities for volume, brightness, workspaces, tracks, notifications and recording, and one surface that morphs into Home, media, notifications, controls, clock, calendar, weather, search, apps, resources, workspaces, wallpapers, recording, notes, clipboard history, shortcuts, Settings and power panels. |
| [`@kiln/workspace`](../../modules/frontend/kiln-workspace) | surface | Ceramics studio desktop: a wall of glazed tiles with clock, kiln-temperature dials, weather and now-playing set into it, and a curved shelf of glazed-pot buttons for apps, workspaces, sound, status, notifications and power. |
| [`@launcher/launchpad`](../../modules/frontend/launchpad) | surface | Searchable, paged application grid. |
| [`@launcher/radial`](../../modules/frontend/radial-launcher) | surface | Ring launcher of running and pinned apps around a clock hub with media controls. |
| [`@launcher/split`](../../modules/frontend/split-launcher) | surface | Two-pane centered application launcher: a wallpaper preview card on the left and a searchable app list on the right. |
| [`@ledger/desk`](../../modules/frontend/ledger-desk) | surface | A green desk blotter with leather corner pockets and a gold-foil ledger emblem, painted as the Ledger wallpaper. |
| [`@ledger/workspace`](../../modules/frontend/ledger-workspace) | surface | A ledger page bound to the left edge: the system state written as ruled ledger entries with tabular figures, and workspaces as index tabs sticking out of the page. |
| [`@lickintosh/widgets`](../../modules/frontend/lickintosh-widgets) | surface | Weather and calendar |
| [`@material/workspace`](../../modules/frontend/material-workspace) | surface | Editable Material desktop with a persistent widget grid, picker, side rail and application dock. |
| [`@meridian/console`](../../modules/frontend/meridian-console) | embedded | Meridian touch console |
| [`@meridian/ribbon`](../../modules/frontend/meridian-ribbon) | embedded | Meridian task ribbon |
| [`@mesh/app-launcher`](../../modules/frontend/app-launcher) | embedded | Searchable application launcher popover for shell bars and shelves, plus a navigation-bar button that opens it. |
| [`@mesh/audio-popover`](../../modules/frontend/audio-popover) | embedded | Compact audio controls popover embedded in the navigation bar. |
| [`@mesh/auth-prompt`](../../modules/frontend/auth-prompt) | surface | The dialog that asks for a password when a program needs administrator access: who asks, for what, and as which user. The shell core talks to polkit and keeps the password; this module only draws the request. |
| [`@mesh/automation-consent`](../../modules/frontend/automation-consent) | surface | Asks the user whether a program may read or operate the shell through the automation socket. |
| [`@mesh/battery-widget`](../../modules/frontend/battery-widget) | embedded | Battery level and estimates for any navigation bar. |
| [`@mesh/blur-test`](../../modules/frontend/blur-test) | surface | Isolated blur debugging surface: a translucent layer surface with mesh.surface.blur enabled. |
| [`@mesh/brightness-widget`](../../modules/frontend/brightness-widget) | embedded | Display brightness control for any navigation bar. |
| [`@mesh/bubble-options`](../../modules/frontend/shared) | embedded | Reusable bubble option picker component. |
| [`@mesh/clock-widget`](../../modules/frontend/clock-widget) | embedded | Localized clock with a keyboard-accessible month calendar for any navigation bar. |
| [`@mesh/composition-editor`](../../modules/frontend/composition-editor) | surface | Replaceable visual editor for author-declared component slots. |
| [`@mesh/debug-inspector`](../../modules/frontend/debug-inspector) | surface | Shell-shipped debug inspector surface for profiling and live shell diagnostics. |
| [`@mesh/dnd-widget`](../../modules/frontend/dnd-widget) | embedded | Do-not-disturb control for any bar: a bell that shows whether notification popups are on and how many notifications are waiting. It toggles do-not-disturb, or with the `panel` prop opens the notification list with do-not-disturb and clear-all. |
| [`@mesh/keybind-help`](../../modules/frontend/keybind-help) | surface | Help window listing every keybind with its description, the focused component's first. |
| [`@mesh/language-popover`](../../modules/frontend/language-popover) | embedded | Compact language selection popover anchored from the navigation bar. |
| [`@mesh/language-widget`](../../modules/frontend/language-widget) | embedded | Language selector trigger for any navigation bar. |
| [`@mesh/level-osd`](../../modules/frontend/level-osd) | surface | Briefly shows the current volume or brightness when it changes. |
| [`@mesh/lock-screen`](../../modules/frontend/lock-screen) | surface | Session lock screen: clock, date, the signed-in user, a password field with a Caps Lock warning, and optional now-playing and notification-count widgets. Shown on a lock surface only while the core session lock is held. |
| [`@mesh/monitor-identify`](../../modules/frontend/monitor-identify) | surface | A click-through overlay shown on every monitor that labels it with its number, connector and model, so settings can identify screens. |
| [`@mesh/navigation-bar`](../../modules/frontend/navigation-bar) | surface | Top-edge navigation bar surface with start, center and end regions for navigation items. |
| [`@mesh/opacity-test`](../../modules/frontend/opacity-test) | surface | Opacity control surface without compositor blur. |
| [`@mesh/overlay-kit`](../../modules/frontend/overlay-kit) | embedded | Shared context menu and dialog for any shell: popups drawn from one set of overlay tokens, with keyboard access, focus return and reduced-motion handling built in. |
| [`@mesh/privacy-indicator`](../../modules/frontend/privacy-indicator) | embedded | A compact, read-only status for active microphone and camera sources. |
| [`@mesh/profile-menu`](../../modules/frontend/profile-menu) | embedded | Searchable desktop preset menu with layout and theme details. |
| [`@mesh/profile-switcher`](../../modules/frontend/profile-switcher) | embedded | Desktop preset switcher with a searchable menu. |
| [`@mesh/quick-settings`](../../modules/frontend/quick-settings) | embedded | Quick settings panel with volume, brightness, theme and language controls. |
| [`@mesh/settings`](../../modules/frontend/settings) | surface | Backend-aware desktop settings for connectivity, audio, display, power, notifications, input, accessibility, apps, default apps, startup apps, privacy, appearance, device details, modules, and diagnostics. |
| [`@mesh/settings-kit`](../../modules/frontend/settings-kit) | embedded | Shared grouped-list components for Settings and mesh.settings.page contributors. |
| [`@mesh/settings-widget`](../../modules/frontend/settings-widget) | embedded | Quick settings and settings launcher for any navigation bar. |
| [`@mesh/text-selection-proof`](../../modules/frontend/text-selection-proof) | surface | Passive proof surface for selectable text and clipboard copy. |
| [`@mesh/theme-selector`](../../modules/frontend/theme-selector) | embedded | Theme selection popover for the navigation bar. |
| [`@mesh/theme-widget`](../../modules/frontend/theme-widget) | embedded | Theme selector trigger for any navigation bar. |
| [`@mesh/touch-gesture-proof`](../../modules/frontend/touch-gesture-proof) | surface | Interactive proof surface for trackpad gestures and touchscreen handlers. |
| [`@mesh/volume-mixer`](../../modules/frontend/volume-mixer) | embedded | Per-application volume and mute rows with an output device choice, for embedding in any popover or panel. |
| [`@mesh/volume-widget`](../../modules/frontend/volume-widget) | embedded | Output volume control with an audio popover for any navigation bar. |
| [`@mesh/window-title-widget`](../../modules/frontend/window-title-widget) | embedded | Title of the focused window for any navigation bar. |
| [`@mesh/workspaces-widget`](../../modules/frontend/workspaces-widget) | embedded | Workspace switcher for any navigation bar. |
| [`@modern/bar`](../../modules/frontend/modern-bar) | surface | Dark Modern bar |
| [`@modern/reserve`](../../modules/frontend/modern-reserve) | surface | Keep the compact bar clear while the player expands over windows. |
| [`@modern/widgets`](../../modules/frontend/modern-widgets) | surface | Dark Modern desktop cards: a market quote, local Git commits and recent replies. |
| [`@nocturne/moon`](../../modules/frontend/nocturne-moon) | embedded | A crescent moon rising over the top-right corner of the nocturne desktop: the time and status rest in its earthshine, workspaces circle its lit edge as moon phases, the current track follows its rim, and the moon opens a quiet night panel with media, levels, notifications and session controls. |
| [`@nocturne/sky`](../../modules/frontend/nocturne-sky) | surface | Full-output night sky for the nocturne desktop: a deep blue gradient, a faint starfield with a few slow twinkles, a low moon haze and a dark ridge along the horizon. |
| [`@observatory/instruments`](../../modules/frontend/observatory-instruments) | embedded | An observing station for daylight, battery endurance, CPU history, network traffic and calendar progress. |
| [`@orbit/bar`](../../modules/frontend/orbit-bar) | surface | Orbit island and floating controls |
| [`@orbit/widgets`](../../modules/frontend/orbit-widgets) | surface | Orbit desktop cards: a market quote, screen-time activity, processor and resource use, and on wide outputs notifications and the weather. |
| [`@paper/margin`](../../modules/frontend/paper-margin) | surface | A hairline left margin that opens into a typographic drawer on hover: applications, workspaces, sound, what is playing, power, network, letters, settings and the shell switcher. |
| [`@paper/page`](../../modules/frontend/paper-page) | surface | A calm e-ink page as the desktop: one large typographic clock with the date written out, and an agenda column with calendar events, a to-do list, letters and what is playing. |
| [`@phosphor/rail`](../../modules/frontend/phosphor-rail) | surface | Phosphor instrument rail on the left edge: a launcher button, a chronometer dial, workspace channels, a dual processor and memory gauge, a volume gauge that opens a fader, a battery gauge, signal bars, and keys for notifications, the instrument lab, settings, shell profiles and power. |
| [`@phosphor/scope`](../../modules/frontend/phosphor-scope) | surface | Phosphor desktop instruments drawn beneath windows: a graticule backdrop, a radar scope whose contacts are the workspaces (busier ones sit nearer the centre; click one to switch), and a bench oscilloscope that traces the playing track with transport keys and a processor-load second channel. |
| [`@phosphor/workspace`](../../modules/frontend/phosphor-workspace) | surface | The phosphor instrument lab: a drawer beside the instrument rail with an epoch decoder, radix viewer, Unix permission bits, a Unicode reader, an RGB decoder and a URL component tool. |
| [`@pocket/workspace`](../../modules/frontend/pocket-workspace) | surface | Handheld-style desktop: a lock-screen clock on the wallpaper and a notification shade pinned to the right edge with big round quick toggles, fat sliders, now playing, a notification stack and a gesture handle that tucks it away. |
| [`@prism/shelf`](../../modules/frontend/prism-shelf) | surface | Compact bottom status capsule and tiled desktop controls. |
| [`@prompt/island`](../../modules/frontend/prompt-island) | surface | Top-centre panel that shows an app search, a wallpaper grid, a power strip or a recorder strip in one place, each opened by its surface alias. |
| [`@prompt/shell`](../../modules/frontend/prompt-shell) | surface | A text-mode desktop inspired by 1980s command-line computers: a two-pane file-manager screen listing applications and system facts in double-line frames, a status line across the top, and a C:\> command line with a block cursor and a function-key bar along the bottom. |
| [`@prose/page`](../../modules/frontend/prose-page) | surface | The page the prose desktop is printed on: a full-output wallpaper with a running head, a folio counting the days of the year, a gutter rule and a large faint pilcrow. |
| [`@prose/shell`](../../modules/frontend/prose-shell) | surface | The whole desktop as one living paragraph set along the bottom of the screen. Every noun phrase is a control: the time and day open the sun and the calendar, the weather opens the forecast, the workspace and the song switch, pause and skip, the volume scrolls, the network and battery open their notes, a closing sentence reaches the notifications, the settings and the other desks, and "Launch an app…" turns into a sentence-shaped launcher. |
| [`@sorbet/workspace`](../../modules/frontend/sorbet-workspace) | surface | Playful pastel desktop: a sprinkle-strewn sorbet wallpaper with a big friendly clock, and a cluster of pastel bubbles in the top-right corner that swell on hover into clock, music, workspace, volume, status, notification, app and power controls. |
| [`@tapedeck/deck`](../../modules/frontend/tapedeck-deck) | embedded | A brushed-metal cassette deck faceplate along the bottom edge: piano-key workspace selectors, a cassette well with turning reels and transport keys for media, a mechanical tape counter clock, VU meters for volume and battery, a signal ladder for the network and a memo lamp for notifications. |
| [`@tapedeck/room`](../../modules/frontend/tapedeck-room) | surface | Full-output wallpaper for the tapedeck desktop: a dim listening room with a walnut acoustic slat wall lit by a warm lamp from below. |
| [`@tapedeck/shelf`](../../modules/frontend/tapedeck-shelf) | surface | A rack of cassettes on the desktop: each tape is a shortcut to one of the user's folders or a chosen file, opened with a click and managed from its context menu. |
| [`@vector/canvas`](../../modules/frontend/vector-desktop) | surface | Vector desktop |
| [`@vector/clock`](../../modules/frontend/vector-clock) | embedded | Angular weekday badge, local time and date. |
| [`@vector/picker`](../../modules/frontend/vector-picker) | embedded | Seven slanted application shortcuts with expanding focus and hover states. |
| [`@vector/spectrum`](../../modules/frontend/vector-spectrum) | embedded | Slim audio spectrum with a silent baseline. |
| [`@wallpaper/carousel`](../../modules/frontend/wallpaper-carousel) | surface | Wallpaper selector widget centred under the bar: an endless strip of tall cards that slide, shrink with distance and pan across their pictures; arrows or scrolling browse, Enter, Space or a click applies. |
| [`@wallpaper/honeycomb`](../../modules/frontend/wallpaper-honeycomb) | surface | Full-screen wallpaper picker: a comb of hexagonal tiles that scrolls sideways, with filters by colour, favourites and name. Look after the hexagon view of skwd-wall (github.com/liixini/skwd-wall), as shown in reddit.com/r/unixporn/comments/1yv436w. |
| [`@wallpaper/parallax`](../../modules/frontend/wallpaper-parallax) | surface | A wallpaper picker with slanted cards and panning previews. The strip fits the output and adds navigation buttons when only one card fits. |
| [`@wallpaper/slice`](../../modules/frontend/wallpaper-slice) | surface | Centered wallpaper slice carousel with a floating filter pill bar: category tabs, colour swatches, search, shuffle, and narrow vertical side strips flanking a large featured preview. |
| [`@widgets/audio-flyout`](../../modules/frontend/audio-flyout) | embedded | Output, input and per-application volume with device selection, as a popover a bar island opens into. |
| [`@widgets/cheatsheet`](../../modules/frontend/cheatsheet) | surface | Compositor shortcut cheatsheet: a dark sheet of the window manager's described keybinds, grouped by section into columns of keycaps and labels. |
| [`@widgets/drawing-canvas`](../../modules/frontend/drawing-canvas) | embedded | Retained two-dimensional drawing commands and named interactive regions. |
| [`@widgets/focus-timer`](../../modules/frontend/focus-timer) | embedded | Focus timer for any bar: rounds of focus and breaks on a dial, do not disturb while focusing and a sound when a phase ends. The session rules are the @widgets/focus-timer/session library. |
| [`@widgets/load-runner`](../../modules/frontend/load-runner) | embedded | A small cat for any bar that sleeps while the processor is quiet and runs faster as load rises. The pace rules are the @widgets/load-runner/pace library. |
| [`@widgets/media-pill`](../../modules/frontend/media-pill) | embedded | Compact now-playing pill with play/pause and a live elapsed time, written in TypeScript as the reference JS component. |
| [`@widgets/power-flyout`](../../modules/frontend/power-flyout) | embedded | Battery details, power modes and backlight control. |
| [`@widgets/window-switcher`](../../modules/frontend/window-switcher) | surface | Keyboard-driven overlay that lists open windows, most recently used first, and switches to the chosen one. |
| [`@workbench/shelf`](../../modules/frontend/workbench-shelf) | embedded | A plywood shelf across the top of the workbench desktop: a toolbox that opens the launcher, parts bins for workspaces, a masking-tape clock, status tags and a breaker switch for the session. |
| [`@workbench/workspace`](../../modules/frontend/workbench-workspace) | embedded | A maker's pegboard covering the desktop: tools hang from pegs as widgets — a shop clock, a tape measure that reads the battery, a spirit level for the volume, a work radio for media, a clipboard of notifications and a shipping tag for the network. |
| [`@xp/shell`](../../modules/frontend/xp-shell) | surface | An early-2000s desktop: a taskbar with a Start button, quick launch, one button per open window and a notification area with balloon notifications, a two-column Start menu, a Turn Off Computer dialog, and a desktop with shortcut icons over a drawn hill. Takes its colours from the Windows XP themes. |
| [`@zenith/bar`](../../modules/frontend/zenith-bar) | surface | Vertical bar forming the left edge of the Zenith frame: application launcher, workspace dots with a travelling active pill, the active window title, a stacked clock, the capture indicator, controls for the network, sound and brightness and notifications, the shell switcher, settings, a power button and, at the bottom, the battery with its charge in percent. The clock, the three controls and the power button each open a drawer beside the bar on hover: calendar and weather, Wi-Fi and Bluetooth, volume and brightness sliders, the notification list, the session menu. The other controls grow their label out of the bar. On a short screen the bar tightens and the window title gives way. |
| [`@zenith/dashboard`](../../modules/frontend/zenith-dashboard) | surface | Dashboard drawer that drops out of the top frame edge: greeting and uptime, weather, a large clock, the month calendar, processor, memory and disk meters and the current track, with Media and Performance tabs. Opens by hovering the middle of the top edge or from the button in the bar clock's calendar panel and closes when the pointer leaves it. |
| [`@zenith/frame`](../../modules/frontend/zenith-frame) | surface | Screen-edge frame with rounded inner corners. The default instance paints the frame on the bottom layer; edge instances reserve the top, right and bottom strips so windows sit inside it. Hovering the middle of the top strip opens the Zenith dashboard. |
| [`@zenith/launcher`](../../modules/frontend/zenith-launcher) | surface | Application launcher drawer that slides out of the bottom edge of the Zenith frame. Opens by hovering the middle of the bottom edge, clicking the bar's Applications button, or using the launcher shortcut. |
| [`@zenith/osd`](../../modules/frontend/zenith-osd) | surface | Volume and brightness drawer that slides out of the right frame edge with two vertical level bars whenever either level changes, then hides. |
| [`@zenith/session`](../../modules/frontend/zenith-session) | surface | Session drawer that slides out of the Zenith bar beside its power button with large suspend, restart and power-off buttons. The Zenith bar's power button toggles it; Escape or an outside click closes it. |

### Compositions (48)

| Module | Description |
| --- | --- |
| [`@aero/desktop`](../../modules/compositions/aero) | Blue glass taskbar and meadow desktop |
| [`@amber/desktop`](../../modules/compositions/amber-crt-desktop) | Amber CRT desktop: the whole screen is a terminal tube in a moulded bezel, with a status line of box-drawing meters across the top, a command-line launcher with function keys along the bottom, and a system monitor, job list, message log and tape-deck player printed on the desktop. |
| [`@anserin/desktop`](../../modules/compositions/anserin) | Twin orbital panels and a floating player |
| [`@blackbox/desktop`](../../modules/compositions/blackbox) | Bevelled toolbar and desktop utilities |
| [`@bnsplit/desktop`](../../modules/compositions/bnsplit) | Edge bar and corner timestamp |
| [`@bubblegum/desktop`](../../modules/compositions/bubblegum-desktop) | Bubblegum desktop with workspaces, running apps and system controls in one left sidebar, and calendar and to-do cards on the right. |
| [`@cyanotype/desktop`](../../modules/compositions/cyanotype-desktop) | Cyanotype desktop: the screen is an architectural blueprint sheet. A gridded Prussian-blue canvas carries a zoned drawing border and a flange drawing; edge strips keep windows inside the border; the bottom-right title block holds the clock, date, sheet (workspace) numbers, network, power, the drawing index launcher and profile switcher, beside general notes for media and revisions and dimension-line meters for volume, power and processor load. |
| [`@cyberpunk/desktop`](../../modules/compositions/cyberpunk) | Signal trace and numbered command deck |
| [`@draftboard/desktop`](../../modules/compositions/draftboard-desktop) | Draftboard desktop: a drafting table. An acrylic day ruler runs along the top edge (hour ticks, a red time cursor, the launcher in the brass corner) and a scale ruler down the left edge (workspace tab stops, network, volume, power, notifications, the profile switcher and a drawer of drafting tools). The desktop is a green cutting mat with angle guides, a set square and a pencil, a T-square whose blade carries the media controls, and a pinned paper card for notifications and jotted notes. |
| [`@drift/desktop`](../../modules/compositions/drift) | Expanding media capsule and floating dock |
| [`@eidos/desktop`](../../modules/compositions/eidos) | Switch between notch, island and full bar |
| [`@folio/desktop`](../../modules/compositions/folio-desktop) | Folio desktop: the screen is a warm two-page magazine spread with a masthead clock, the current track set as a pull quote and a contents page of applications, closed by a running footer of small-caps status footnotes and workspace page numbers. |
| [`@forest/desktop`](../../modules/compositions/forest) | Olive monospace desktop, media bar, system and power panels and matching lock screen. |
| [`@frost/desktop`](../../modules/compositions/frost-desktop) | Frost desktop, inspired by late-2000s computers: a translucent taskbar with a round start button and large application buttons, a glass start menu with search, and an aurora desktop with clock and system gadgets. |
| [`@glass/chooser`](../../modules/compositions/glass-chooser) | Choose a shell from a glass panel |
| [`@glass/desktop`](../../modules/compositions/glass) | Liquid-glass desktop: floating top bar of glass pills, desktop player with spectrum and weather cards, a bottom dock with an app grid, notification toasts, a dashboard and a parallax wallpaper picker, in the liquid glass theme. |
| [`@glass/liquid-desktop`](../../modules/compositions/liquid-glass-desktop) | Floating top panel and bottom application shelf. |
| [`@graphite/desktop`](../../modules/compositions/graphite-desktop) | Graphite desktop: the screen is a spiral-bound pencil sketchbook. Sketched cards are taped to the page at slight angles (clock, calendar, record player, scribbled notifications) beside a perspective study, and a margin column on the right edge carries doodled status, circled page (workspace) numbers, the launcher and the profile switcher. |
| [`@halo/desktop`](../../modules/compositions/halo) | A bare desktop with one orb that opens a radial launcher of apps, a clock hub and media wedges. |
| [`@island/desktop`](../../modules/compositions/island) | A dynamic-island desktop: one black pill at the top of the screen with live activities, which morphs into every panel of the shell. Wallpaper, Settings and the lock screen complete it. |
| [`@kiln/desktop`](../../modules/compositions/kiln-desktop) | Ceramics studio: a wall of glazed tiles holding the clock, kiln-temperature dials, weather and now-playing, above a curved shelf of glazed-pot buttons. |
| [`@ledger/desktop`](../../modules/compositions/ledger-desktop) | Ledger desktop: a ruled ledger page bound to the left edge records the system state as entries with tabular figures, coloured index tabs stick out of the page for workspaces, all on a green felt desk blotter. |
| [`@lickintosh/desktop`](../../modules/compositions/lickintosh) | Translucent status bar, desktop calendar and forecast with a floating control center. |
| [`@macshell/desktop`](../../modules/compositions/macshell) | Mountain glass menu, calendar and music dock |
| [`@material/desktop`](../../modules/compositions/material-desktop) | Material reference desktop composition. |
| [`@meridian/desktop`](../../modules/compositions/meridian-desktop) | Touch-oriented task ribbon and command rail in amber and lilac. |
| [`@mesh/desk`](../../modules/compositions/desk) | The default MESH desktop composition: a top navigation bar with the app launcher, notifications and quick settings over a theme-coloured wallpaper, bound to the PipeWire and backlight providers. |
| [`@mesh/host-hyprland`](../../modules/compositions/host-hyprland) | Machine service defaults for Hyprland with PipeWire and NetworkManager. Select this host in the root module graph. |
| [`@mesh/minimal`](../../modules/compositions/minimal) | Floating monochrome clock, radio switches, levels, notifications and wallpaper strip. |
| [`@modern/desktop`](../../modules/compositions/dark-modern) | Dark Modern desktop with an expanding media bezel, activity cards and music lock screen. |
| [`@nocturne/desktop`](../../modules/compositions/nocturne-desktop) | Nocturne desktop: a calm, starlit night with nothing on screen but a crescent moon rising over the top-right corner. Time and status rest in its earthshine, workspaces circle its lit edge as moon phases, the current track follows its rim, and the moon opens a quiet night panel. |
| [`@observatory/desktop`](../../modules/compositions/observatory-desktop) | Indigo desktop instruments above a dusk gradient with a bottom launcher shelf. |
| [`@orbit/desktop`](../../modules/compositions/orbit) | A floating island and desktop cards inspired by the Orbit reference. |
| [`@paper/desktop`](../../modules/compositions/paper-desktop) | Paper desktop: a calm e-ink page with one large typographic clock and an agenda column of calendar events and things to do; all other chrome waits in a hairline left margin that opens on hover. Flat, no shadows, one ink and one red. |
| [`@phosphor/desktop`](../../modules/compositions/phosphor-desktop) | Phosphor desktop: a green instrument cluster. A vertical rail of round gauges on the left edge (chronometer, workspace channels, processor and memory, volume, battery, signal), a radar scope whose contacts are the workspaces, and a bench oscilloscope tracing the playing track, all on a graticule backdrop. An instrument lab of developer tools slides out of the rail. |
| [`@pocket/desktop`](../../modules/compositions/pocket-desktop) | Handheld-style desktop: a lock-screen clock on the wallpaper and a notification shade pinned to the right edge with round quick toggles, fat sliders, now playing and a notification stack. |
| [`@pocket/dots`](../../modules/compositions/pocket-dots) | Pixel clock and wallpaper reveal |
| [`@prism/desktop`](../../modules/compositions/prism-desktop) | Prism desktop with a bottom capsule, tiled control center and graphite settings. |
| [`@prompt/desktop`](../../modules/compositions/prompt-desktop) | Prompt desktop, inspired by 1980s command-line computers: a text-mode screen with a two-pane directory of applications and system facts, a status line across the top, and a C:\> command line with function keys along the bottom. |
| [`@prose/desktop`](../../modules/compositions/prose-desktop) | Prose desktop: no bars, no icons, no dock. The interface is a single paragraph along the bottom of an ink-dark page, and every noun phrase in it is a control. |
| [`@rammi/desktop`](../../modules/compositions/rammi) | Paper telemetry and mechanical illustration |
| [`@sorbet/desktop`](../../modules/compositions/sorbet-desktop) | Playful pastel desktop: a sprinkle-strewn sorbet wallpaper with a big friendly clock and a cluster of pastel bubbles in the top-right corner that swell on hover into clock, music, workspace, volume, status, notification, app and power controls. |
| [`@tapedeck/desktop`](../../modules/compositions/tapedeck-desktop) | Tapedeck desktop: the bottom of the screen is a brushed-metal cassette deck faceplate with piano-key workspace selectors, a cassette well and transport keys for media, a tape-counter clock, VU meters for volume and battery and a signal ladder, over a dim walnut listening room with a rack of cassette shortcuts to folders and files. |
| [`@vector/desktop`](../../modules/compositions/vector) | Midnight desktop with a fixed clock, slanted app picker, live spectrum and Glass dock. |
| [`@wayhorn/desktop`](../../modules/compositions/wayhorn) | Aurora ribbons, analog gadget and graphite taskbar |
| [`@workbench/desktop`](../../modules/compositions/workbench-desktop) | Workbench desktop: the whole screen is a maker's pegboard with tools hung on pegs as widgets — a shop clock, a tape measure reading the battery, a spirit level for the volume, a work radio for media, a notifications clipboard and a network tag — under a plywood shelf of workspace bins, a toolbox launcher and a masking-tape clock. |
| [`@xp/desktop`](../../modules/compositions/windows-xp-desktop) | Windows XP desktop: taskbar with Start menu, quick launch and one button per window, a hill desktop with shortcut icons, a Turn Off Computer dialog, and title bars on Hyprland windows when the mesh-titlebars plugin is installed. |
| [`@zenith/desktop`](../../modules/compositions/zenith-desktop) | Zenith desktop: a thin frame around the screen with rounded inner corners, a vertical bar forming its left edge, and drawers that slide out of it — a dashboard from the top edge, a session menu from the bar beside its power button, volume and brightness levels from the right edge, plus notifications against it. Inspired by the Caelestia Quickshell shell. |

### Backends (39)

| Module | Description |
| --- | --- |
| [`@mesh/atspi-accessibility`](../../modules/backend/atspi-accessibility) | Desktop accessibility status through the session AT-SPI bus launcher. |
| [`@mesh/backlight-brightness`](../../modules/backend/backlight-brightness) | Display backlight backend using brightnessctl. |
| [`@mesh/bluetoothctl-bluetooth`](../../modules/backend/bluetoothctl-bluetooth) | Bluetooth adapter and devices through BlueZ bluetoothctl. |
| [`@mesh/cava-visualizer`](../../modules/backend/cava-visualizer) | Audio spectrum from cava, idle while silent. Use 24 bands for small meters or 138 for wide displays. |
| [`@mesh/coinbase-quotes`](../../modules/backend/coinbase-quotes) | Quote provider backed by keyless Coinbase Exchange hourly candles, with Kraken as fallback. Off until its `enabled` setting is set. |
| [`@mesh/device-info`](../../modules/backend/device-info) | Linux device-information backend for system settings. |
| [`@mesh/freedesktop-notifications`](../../modules/backend/freedesktop-notifications) | Desktop notification daemon: owns org.freedesktop.Notifications on the session bus and publishes what applications send. |
| [`@mesh/hypridle-idle`](../../modules/backend/hypridle-idle) | Idle dimming, screen off, lock and suspend through a MESH-owned hypridle instance, and Caffeine through Wayland idle inhibition. |
| [`@mesh/hyprland-apps`](../../modules/backend/hyprland-apps) | Pinned, running and installed applications for docks and launchers: XDG desktop entries joined with Hyprland clients, launched as desktop entries and focused through hyprctl. |
| [`@mesh/hyprland-config`](../../modules/backend/hyprland-config) | Opt-in Hyprland integration: binds keys to MESH actions, takes the window look, animations and window rules from the active theme (--window-* tokens), the shell and the user, drives the hyprglass plugin for MESH's glass layers and the mesh-titlebars plugin for window title bars, written to a MESH-owned Lua include. Per-theme overrides live in `themes`. |
| [`@mesh/hyprland-display`](../../modules/backend/hyprland-display) | Display outputs, scale, adaptive sync, HDR and night light through Hyprland and hyprsunset. |
| [`@mesh/hyprland-input`](../../modules/backend/hyprland-input) | Pointer, touchpad and cursor options, keyboard layouts and switching shortcuts through Hyprland. |
| [`@mesh/hyprland-keybinds`](../../modules/backend/hyprland-keybinds) | Hyprland keybinds read from the Lua config: every hl.bind with a description, grouped by its --##! section comments. |
| [`@mesh/hyprland-surface-geometry`](../../modules/backend/hyprland-surface-geometry) | Report compositor layer rectangles in output-local logical coordinates through Hyprland IPC. |
| [`@mesh/hyprland-wm`](../../modules/backend/hyprland-wm) | Hyprland compositor backend — workspace state over ext-workspace, window state over Hyprland's IPC sockets. |
| [`@mesh/ics-calendar`](../../modules/backend/ics-calendar) | Upcoming calendar events from the .ics files of one local directory. Nothing is fetched from the network. |
| [`@mesh/local-tasks`](../../modules/backend/local-tasks) | A task list kept in the provider's own storage: nothing leaves the machine. |
| [`@mesh/modern-insights`](../../modules/backend/modern-insights) | Private local app durations, workspace commits, response counts and timed lyrics. |
| [`@mesh/mpris-media`](../../modules/backend/mpris-media) | MPRIS now-playing provider over playerctl, with remote cover art cached locally. |
| [`@mesh/networkmanager-network`](../../modules/backend/networkmanager-network) | NetworkManager provider: connectivity, primary connection and Wi-Fi networks read over D-Bus; nmcli for controls. |
| [`@mesh/nmcli-network-details`](../../modules/backend/nmcli-network-details) | Wi-Fi details, saved networks, VPN and hotspot through NetworkManager nmcli. |
| [`@mesh/open-meteo-weather`](../../modules/backend/open-meteo-weather) | Weather provider backed by the keyless Open-Meteo forecast API, located by settings or by IP. |
| [`@mesh/pipewire-audio`](../../modules/backend/pipewire-audio) | Audio backend using PipeWire |
| [`@mesh/pipewire-sounds`](../../modules/backend/pipewire-sounds) | Decides when desktop events make a sound and plays the sound theme's cues through PipeWire. |
| [`@mesh/power-profiles-daemon`](../../modules/backend/power-profiles-daemon) | Power profiles through power-profiles-daemon. |
| [`@mesh/proc-system`](../../modules/backend/proc-system) | Live system load from /proc and /sys: processor, graphics adapter, memory, root disk, temperatures and network throughput. |
| [`@mesh/pulseaudio-audio`](../../modules/backend/pulseaudio-audio) | Audio backend using PulseAudio |
| [`@mesh/status-notifier-tray`](../../modules/backend/status-notifier-tray) | StatusNotifier watcher and host, using an existing watcher when available. |
| [`@mesh/sysfs-hardware`](../../modules/backend/sysfs-hardware) | Machine identity, processor, memory, graphics and storage from /sys, /proc, df and lspci. |
| [`@mesh/systemd-session`](../../modules/backend/systemd-session) | Session power provider over systemctl: suspend, power off and reboot through logind. |
| [`@mesh/timedatectl-time`](../../modules/backend/timedatectl-time) | Time zone and network time through systemd timedatectl. |
| [`@mesh/upower-power`](../../modules/backend/upower-power) | Power/battery backend reading UPower over D-Bus. |
| [`@mesh/wallpaper-directory`](../../modules/backend/wallpaper-directory) | Wallpaper library from the Prism theme and one directory, with cached thumbnails, panoramas and average colours made by ImageMagick. |
| [`@mesh/wf-recorder`](../../modules/backend/wf-recorder) | Screen recording provider over wf-recorder; recordings land in the XDG videos directory. |
| [`@mesh/wl-clipboard-history`](../../modules/backend/wl-clipboard-history) | Clipboard history over wl-clipboard: the last 25 text copies, kept in memory only. Copies a password manager marks as secret are skipped. |
| [`@mesh/wpctl-audio-devices`](../../modules/backend/wpctl-audio-devices) | Audio devices and application streams through WirePlumber wpctl. |
| [`@mesh/xdg-autostart`](../../modules/backend/xdg-autostart) | Startup applications from the XDG autostart directories: list, add, remove and switch entries on or off. |
| [`@mesh/xdg-default-apps`](../../modules/backend/xdg-default-apps) | Default applications per kind of content, from installed desktop entries and xdg-mime. |
| [`@mesh/xdg-places`](../../modules/backend/xdg-places) | The home directory, the XDG user directories that exist and the user's own shortcuts to folders and files. Reads user-dirs.dirs and never writes it; shortcuts live in the provider's storage. |

### Interfaces (39)

| Module | Description |
| --- | --- |
| [`@mesh/accessibility-interface`](../../modules/interfaces/accessibility) | Desktop accessibility support for assistive tools. |
| [`@mesh/apps-interface`](../../modules/interfaces/apps) | Standard pinned, running and installed application contract for docks and launchers. |
| [`@mesh/audio-devices-interface`](../../modules/interfaces/audio-devices) | Audio output and input devices and per-application streams, independent of its providers. |
| [`@mesh/audio-interface`](../../modules/interfaces/audio) | Base audio interface contract for frontend modules and backend providers. |
| [`@mesh/autostart-interface`](../../modules/interfaces/autostart) | Standard startup-application contract: the entries started with the session, independent of its providers. |
| [`@mesh/bluetooth-interface`](../../modules/interfaces/bluetooth) | Standard Bluetooth adapter and device contract, independent of its providers. |
| [`@mesh/brightness-interface`](../../modules/interfaces/brightness) | Standard brightness service contract, independent of its providers. |
| [`@mesh/calendar-interface`](../../modules/interfaces/calendar) | Calendar events contract: the upcoming events of the user's calendars, in start order. |
| [`@mesh/clipboard-interface`](../../modules/interfaces/clipboard) | Clipboard history contract: recent text copies held in memory, newest first, with copy-back, removal and a pause switch. |
| [`@mesh/compositor-interface`](../../modules/interfaces/compositor) | Compositor configuration contract: whether MESH manages a part of the compositor's configuration (shell keybinds, theme-derived appearance, window rules, compositor glass) and the state of that managed configuration. |
| [`@mesh/default-apps-interface`](../../modules/interfaces/default-apps) | Standard default-application contract: which installed application opens each kind of content, independent of its providers. |
| [`@mesh/device-interface`](../../modules/interfaces/device) | Base device-information interface for settings and system surfaces. |
| [`@mesh/display-interface`](../../modules/interfaces/display) | Standard display output and comfort contract, independent of its providers. |
| [`@mesh/hardware-interface`](../../modules/interfaces/hardware) | Standard machine identity, processor, memory, graphics and storage contract, independent of its providers. |
| [`@mesh/idle-interface`](../../modules/interfaces/idle) | Standard idle and screen-lock policy contract, independent of its providers. |
| [`@mesh/input-interface`](../../modules/interfaces/input) | Standard pointer, touchpad and keyboard layout contract, independent of its providers. |
| [`@mesh/insights-interface`](../../modules/interfaces/insights) | Local desktop activity: app durations by period, daily screen-time and commit history, response counts and timed lyrics. |
| [`@mesh/media-interface`](../../modules/interfaces/media) | Standard now-playing media contract (MPRIS-shaped), independent of its providers. |
| [`@mesh/network-details-interface`](../../modules/interfaces/network-details) | Detailed Wi-Fi, saved-network, VPN and hotspot information and control, independent of its providers. |
| [`@mesh/network-interface`](../../modules/interfaces/network) | Standard network connectivity and Wi-Fi contract, independent of its providers. |
| [`@mesh/notifications-interface`](../../modules/interfaces/notifications) | Desktop notification contract: the current notification list, which ones are popped up, and do-not-disturb. |
| [`@mesh/places-interface`](../../modules/interfaces/places) | Places contract: the user's standard folders and their own shortcuts to folders and files, with a request to open one. |
| [`@mesh/power-interface`](../../modules/interfaces/power) | Standard power service contract, independent of its providers. |
| [`@mesh/power-profile-interface`](../../modules/interfaces/power-profile) | Standard power profile contract, independent of its providers. |
| [`@mesh/quotes-interface`](../../modules/interfaces/quotes) | Market quote contract: instrument, price, change over a stated window, samples and freshness. |
| [`@mesh/recorder-interface`](../../modules/interfaces/recorder) | Standard screen-recording status and control contract. |
| [`@mesh/session-interface`](../../modules/interfaces/session) | Standard contract for ending or pausing the machine session: suspend, log out, power off and reboot. |
| [`@mesh/shell-ui-interface`](../../modules/interfaces/shell-ui) | UI extension point contracts: the named regions a host surface renders foreign module UI into. |
| [`@mesh/sounds-interface`](../../modules/interfaces/sounds) | Desktop sound cues, named as in the freedesktop sound naming specification. |
| [`@mesh/surface-geometry-interface`](../../modules/interfaces/surface-geometry) | Output-local placement of compositor layer surfaces. |
| [`@mesh/system-interface`](../../modules/interfaces/system) | Live system load contract: processor, graphics, memory, disk, temperature and network throughput. |
| [`@mesh/tasks-interface`](../../modules/interfaces/tasks) | Task list contract: titled tasks that are open or done, with an optional due date. |
| [`@mesh/time-interface`](../../modules/interfaces/time) | Standard time zone and clock synchronisation contract, independent of its providers. |
| [`@mesh/tray-interface`](../../modules/interfaces/tray) | StatusNotifier tray items and activation controls. |
| [`@mesh/visualizer-interface`](../../modules/interfaces/visualizer) | Audio spectrum contract: bar levels of what is currently playing. |
| [`@mesh/wallpapers-interface`](../../modules/interfaces/wallpapers) | Wallpaper library contract: the images a picker offers. Selecting one is mesh.theme.set_backdrop_image. |
| [`@mesh/weather-interface`](../../modules/interfaces/weather) | Standard current-conditions, hourly and daily forecast contract, independent of its providers. |
| [`@mesh/wm-interface`](../../modules/interfaces/wm) | Standard wm service contract, independent of its providers. |
| [`@mesh/wm-keybinds-interface`](../../modules/interfaces/wm-keybinds) | Compositor keybind contract: the window manager's own shortcuts, grouped into the sections its config declares, for cheatsheets. |

### Libraries (19)

| Module | Description |
| --- | --- |
| [`@amber/crt-material`](../../modules/libraries/crt-material) | Shared cathode-ray display roles: bezel plastic, tube glass, phosphor intensities, halo, scanline and vignette. Defaults follow any theme; the amber-crt and phosphor themes tune them with an @module block. |
| [`@glass/material`](../../modules/libraries/glass-material) | Shared liquid-glass surface, text, accent, rim and shadow roles. Defaults follow any theme; themes tune them with an @module block. |
| [`@mesh/audio`](../../modules/frontend/audio) | Audio presentation model: the default output's level, mute state and icon, its volume actions, and the per-application mixer, for any audio frontend. |
| [`@mesh/bluetooth`](../../modules/frontend/bluetooth) | Bluetooth presentation model: the adapter's power state, the connected device, the paired and nearby devices as one list, and the adapter and connection actions, for any Bluetooth frontend. |
| [`@mesh/brightness`](../../modules/frontend/brightness) | Brightness presentation model: the display backlight's level and icon, and its set and step actions, for any brightness frontend. |
| [`@mesh/calendar`](../../modules/frontend/calendar) | Calendar model: the upcoming events of mesh.calendar in start order, grouped by local day, with the days of a month that hold events, for any calendar frontend. |
| [`@mesh/clock`](../../modules/frontend/clock) | Local time, hour cycles, date labels and month grids with a configurable first weekday. |
| [`@mesh/drawing`](../../modules/libraries/drawing) | Geometry and retained drawing command helpers for MESH components. |
| [`@mesh/keyboard-layout`](../../modules/libraries/keyboard-layout) | Short labels for XKB keyboard layout names, for any layout indicator. |
| [`@mesh/media`](../../modules/frontend/media) | Media presentation model: the current track, its playback state, live position and play/pause icon, and the transport actions, for any media frontend. |
| [`@mesh/network`](../../modules/frontend/network) | Network presentation model: the primary connection's kind, name, signal strength and icon, the visible Wi-Fi networks, and the Wi-Fi actions, for any network frontend. |
| [`@mesh/notifications`](../../modules/frontend/notifications) | Notifications presentation model: unread count, do-not-disturb state, normalized notification and popup lists, popup events, and notification actions, for any notification frontend. |
| [`@mesh/power`](../../modules/frontend/power) | Power presentation model: the battery level, charging state, low-charge flags, icon and time estimates, for any battery frontend. |
| [`@mesh/presets`](../../modules/frontend/presets) | Desktop preset names and layout descriptions for the switcher and Settings. |
| [`@mesh/system`](../../modules/frontend/system) | System load presentation model: processor, memory, disk, graphics, network throughput and uptime readers and formatters, for any system monitor frontend. |
| [`@mesh/tasks`](../../modules/frontend/tasks) | Task list model: the tasks of mesh.tasks with open and done counts, due-date arithmetic, and guarded add, toggle, rename, due and remove actions, for any task frontend. |
| [`@mesh/theme-catalog`](../../modules/frontend/theme-catalog) | Reads the installed themes and other large fields of the mesh.theme state, fetching them from its details when the inline snapshot leaves them out. |
| [`@mesh/weather`](../../modules/frontend/weather) | Weather presentation model: current conditions, temperature formatting, semantic weather icons, hourly and daily forecasts, and refresh, for any weather frontend. |
| [`@mesh/workspaces`](../../modules/frontend/workspaces) | Workspaces presentation model: the workspace strip, the focused window summary, and workspace switching, for any window-manager frontend. |

### Themes (37)

| Module | Description |
| --- | --- |
| [`@aero/theme`](../../modules/themes/frutiger-aero) | Frutiger Aero palette on Material surfaces: sky and aqua blues with grass-green accents, solid tonal surfaces and elevation shadows. Aero Day (light) and Aero Night (dark). |
| [`@amber/theme`](../../modules/themes/amber-crt) | An amber mainframe terminal: phosphor on a dark tube, square edges, condensed monospace type and quick stepped motion. |
| [`@bubblegum/theme`](../../modules/themes/bubblegum) | Bubblegum: chunky pastel pink and lavender with deep plum outlines, hard offset shadows, large radii; Fredoka and Nunito. |
| [`@cyanotype/theme`](../../modules/themes/cyanotype) | A cyanotype drafting desk with Prussian blue prints, pale proofs and fine ruled controls. |
| [`@draftboard/theme`](../../modules/themes/draftboard) | A drafting table: green cutting mat, cream acrylic rulers with black ink, brass and walnut fittings and a red time cursor. |
| [`@folio/theme`](../../modules/themes/gruvbox-folio) | Gruvbox Folio: a retro magazine in the Gruvbox palette — cream newsprint, warm charcoal ink, burnt-orange and red accents with a three-colour stripe, heavy display serif mastheads, book-face body text and monospaced kickers, square corners and offset print shadows. |
| [`@forest/theme`](../../modules/themes/forest-night) | Olive-black surfaces, lichen highlights and monospaced controls. |
| [`@frost/theme`](../../modules/themes/frost) | A cool glass look inspired by late-2000s desktops: pale translucent title surfaces with a gloss line, cool white pages, sky-blue and teal accents, softly rounded controls and blurred window frames. |
| [`@glass/glossy-theme`](../../modules/themes/glossy-glass) | Glossy glass theme: neutral translucent glass with blurred, bubble-like pills, a narrow squircle lens edge, system-blue accents and Inter type. |
| [`@glass/liquid-theme`](../../modules/themes/liquid-glass) | Liquid glass theme: neutral translucent white glass over a deep blue base, system-blue accents and Inter type. |
| [`@glass/vitrum`](../../modules/themes/vitrum) | Vitrum palette on Material surfaces: violet accent with a mint second hue, solid tonal surfaces and elevation shadows, with dark and light modes. |
| [`@graphite/theme`](../../modules/themes/graphite) | A pencil sketchbook: warm grained paper, graphite strokes, hand lettering and taped-in cards. |
| [`@kiln/theme`](../../modules/themes/kiln) | Ceramics studio theme: terracotta tile wall, glazed celadon, cobalt, ochre and copper accents, chunky serif type. |
| [`@ledger/theme`](../../modules/themes/ledger) | Ledger: cream account-book paper ruled in blue-green with red margin lines, blue-black ink, ledger green and stamp red, Century Schoolbook text and typewriter figures, square corners and no shadows. |
| [`@meridian/theme`](../../modules/themes/meridian) | Amber, ochre, lilac and warm black for a touch-oriented command deck. |
| [`@mesh/material`](../../modules/themes/material) | Material theme: solid tonal surfaces, elevation shadows and Material motion, with dark and light modes. No glass effects. |
| [`@modern/ink`](../../modules/themes/dark-modern) | Near-black panels, graphite insets, crisp white type and blue selection. |
| [`@nocturne/theme`](../../modules/themes/nocturne) | Nocturne: a calm night palette of ink blue and moonlight at very low brightness, soft glows, slow easing and an italic book face. |
| [`@observatory/theme`](../../modules/themes/observatory) | Midnight indigo, cold starlight and a coral horizon for a compact telemetry desktop. |
| [`@paper/theme`](../../modules/themes/paper) | Paper: an e-ink page — warm off-white stock, near-black ink and a single vermilion, Palatino text with a hairline-thin display serif, square corners, hairline rules, no shadows and almost no motion. |
| [`@phosphor/theme`](../../modules/themes/phosphor) | Green phosphor instrument panel: oscilloscope traces and radar sweeps on a black glass graticule, round gauges, geometric monospace type and slow phosphor-decay motion. |
| [`@pocket/theme`](../../modules/themes/pocket) | Handheld theme: deep dusk wallpaper, near-black cards, lime accents and rounded phone-style type. |
| [`@prism/theme`](../../modules/themes/prism) | Graphite, pearl and spectral blue with a polished ribbon wallpaper. |
| [`@prompt/theme`](../../modules/themes/prompt) | A text-mode look inspired by 1980s command-line computers: sixteen colours, square corners, monospace type, hard one-cell shadows and instant motion. The light mode is the blue screen with grey dialog boxes; the dark mode is grey on black. |
| [`@prose/theme`](../../modules/themes/prose) | Prose: an editorial palette for a desktop written as a paragraph. Ink-black page with cream text and vermilion links (dark, default) or cream paper with oxblood links (light); Noto Serif Display headlines over TeX Gyre Pagella body text, hairline rules and almost no rounding. |
| [`@sorbet/theme`](../../modules/themes/sorbet) | Playful pastel theme: strawberry, mint, lemon and lilac sorbet colours on cream with heavy rounded type. |
| [`@tapedeck/theme`](../../modules/themes/tapedeck) | Tapedeck: brushed aluminium faceplates with black engraving, amber VU lamps, chrome piano keys and walnut cheeks in a dim listening room; condensed grotesque labels. |
| [`@themes/catppuccin-mocha`](../../modules/themes/catppuccin-mocha) | Catppuccin Mocha theme palette on Material surfaces. |
| [`@themes/gruvbox-dark`](../../modules/themes/gruvbox-dark) | Gruvbox Dark theme palette on Material surfaces. |
| [`@themes/midnight`](../../modules/themes/midnight) | Midnight blue windows with cobalt edges, lavender text and a soft blue halo. |
| [`@themes/neon-signal`](../../modules/themes/neon-signal) | Near-black panels, cyan traces and signal red highlights. |
| [`@themes/nord`](../../modules/themes/nord) | Nord theme palette on Material surfaces. |
| [`@themes/onyx`](../../modules/themes/onyx) | Onyx palette: a pitch-black, slightly translucent island over a black base with vibrant magenta, orchid and coral accents and 13 px window rounding; dark (default) and light modes. Inspired by the DynamicShell Quickshell island. |
| [`@themes/tokyo-night`](../../modules/themes/tokyo-night) | Tokyo Night theme palette on Material surfaces. |
| [`@workbench/theme`](../../modules/themes/workbench) | Workbench: hardboard pegboard browns, plywood, masking tape and marker ink with safety red and tape-measure yellow; a casual marker face. |
| [`@xp/theme`](../../modules/themes/windows-xp) | Windows XP in its seven B00merang colour schemes (Luna, Homestead, Metallic, Royale, Royale Noir, Zune and Embedded): beige dialogs, glossy buttons with an orange hover glow, green block progress bars, and title bar skins for the mesh-titlebars Hyprland plugin. |
| [`@zenith/theme`](../../modules/themes/zenith) | Zenith palette: Material 3 tonal surfaces seeded from a periwinkle accent with an orchid third hue, Rubik type and generous 12–25 px rounding; dark (default) and light modes. Inspired by the Caelestia Quickshell shell. |

### Icon packs (2)

| Module | Description |
| --- | --- |
| [`@mesh/icons-default`](../../modules/icon-packs/default) | Default MESH icon binding. Maps shell logical names to freedesktop hicolor icon names. Acts as a sane baseline that works on any Linux system with a hicolor-compatible icon theme installed. |
| [`@mesh/icons-material-symbols`](../../modules/icon-packs/material-symbols) | Bundled Google Material Symbols Rounded variable icon pack with CSS fill, weight, grade, and optical-size axes. |

### Sound packs (6)

| Module | Description |
| --- | --- |
| [`@mesh/sounds-calm`](../../modules/sound-packs/calm) | Soft felt mallets in a small warm room. The default MESH sound theme. |
| [`@mesh/sounds-glass`](../../modules/sound-packs/glass) | Rung crystal and water drops with long, bright air. |
| [`@mesh/sounds-millennium`](../../modules/sound-packs/millennium) | Electric piano, glockenspiel and airy strings in the spirit of early-2000s desktops. |
| [`@mesh/sounds-pocket`](../../modules/sound-packs/pocket) | Pulse waves and tiny arpeggios from a handheld console. |
| [`@mesh/sounds-terminal`](../../modules/sound-packs/terminal) | Speaker beeps, relay clicks and line-printer chatter from a CRT terminal. |
| [`@mesh/sounds-timber`](../../modules/sound-packs/timber) | Marimba, kalimba and knuckles on a wooden board. |

<!-- module-index:end -->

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

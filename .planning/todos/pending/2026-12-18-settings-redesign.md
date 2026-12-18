# Settings redesign: from cards to grouped lists

Backlog: "Settings redesign phase 2" in `docs/BACKLOG.md`.
Phase 1 shipped on branch `worktree-agent-a91d76648c750fdbc`. It added the
shared kit and moved Wi-Fi & Network, Bluetooth, Display and Appearance onto it
(2026-12-18 log). Phase 2 is the rest of this note.

## Problem

Every Settings section was a bordered card, with an uppercase micro-title
inside the card. A page was a stack of cards of equal weight:

- Wi-Fi and the legacy renderer laid those cards out as a two-lane masonry with
  ragged columns.
- Object lists such as networks and devices were text-only nav rows. A command
  like "Scan for networks" looked like a setting.
- Display put four full-width Move slabs, four orientation slabs and a primary
  radio row in one card, plus a Monitors list that repeated the canvas.
- Appearance put cards inside cards.

Nothing stood out because everything was framed the same way.

## Research (what the platforms and the craft literature agree on)

**Group with space and a heading, not a box per group.**
- GNOME uses boxed lists only for small fixed sets and list views for large or
  changing ones. `AdwPreferencesGroup` gives each group a title, a description
  and a header suffix for actions.
  - <https://developer.gnome.org/hig/patterns/containers/boxed-lists.html>
  - <https://gnome.pages.gitlab.gnome.org/libadwaita/doc/main/class.PreferencesGroup.html>
- KDE: "avoid unnecessary frames".
  - <https://develop.kde.org/hig/displaying_content/>
  - <https://develop.kde.org/hig/layout_and_nav/>
- Refactoring UI: "use fewer borders"; let spacing separate groups.
  - <https://www.refactoringui.com/>
- Gestalt proximity: <https://www.nngroup.com/articles/gestalt-proximity/>
- Cards suit heterogeneous content, not lists of similar items:
  <https://www.nngroup.com/articles/cards-component/>

**One setting per row, in one consistent grid.** The row has a leading icon,
then a title, then a secondary line, then a right-aligned control.
- A trailing chevron means only "opens a subpage".
  - GNOME ActionRow: <https://gnome.pages.gitlab.gnome.org/libadwaita/doc/main/class.ActionRow.html>
  - Fluent SettingsCard: <https://learn.microsoft.com/en-us/dotnet/communitytoolkit/windows/settingscontrols/settingscard>
- The secondary line carries status.
  - Android: <https://developer.android.com/design/ui/mobile/guides/patterns/settings>
  - Android: <https://source.android.com/docs/core/settings/settings-guidelines>
- The Ventura System Settings critiques describe what goes wrong without this
  discipline: inconsistent chevrons and controls, and settings buried.
  - <https://sixcolors.com/post/2022/08/ways-to-make-macos-ventura-system-settings-better/>
  - <https://eclecticlight.co/2022/09/20/system-settings-in-ventura-a-turn-for-the-worse/>

**A single readable column.**
- Fluent uses a column about 1000 px wide, with section headers about 30 px
  above and 6 px below, and about 4 px between items. Breadcrumbs only when
  there are three or more levels.
  - <https://learn.microsoft.com/en-us/windows/apps/design/app-settings/guidelines-for-app-settings>
  - <https://learn.microsoft.com/en-us/windows/apps/design/controls/breadcrumbbar>
- Apple uses grouped lists with headers, footers and space, and asks you to
  minimise the number of settings.
  - <https://developer.apple.com/design/human-interface-guidelines/settings>
  - <https://developer.apple.com/design/human-interface-guidelines/lists-and-tables>

**Lead with the entity and its master switch.**
- Android's entity header and Fluent's top-of-page toggle put the Wi-Fi or
  Bluetooth radio first, with its status.
- Dependent settings sit under their parent and are disabled when it is off.
  The description says why.

**Progressive disclosure, at most two levels.**
- Fold less-used rows behind an expander inside their group. There is no
  catch-all "Advanced" page.
  - <https://www.nngroup.com/articles/progressive-disclosure/>
  - <https://develop.kde.org/hig/simple_by_default/>
  - <https://develop.kde.org/hig/powerful_when_needed/>
  - Fluent SettingsExpander (nest only one level).
- Use switches only for settings that apply at once:
  <https://www.nngroup.com/articles/toggle-switch-guidelines/>

**Hierarchy by de-emphasis.**
- If everything is contrasted, nothing is:
  <https://www.nngroup.com/articles/visual-hierarchy-ux-definition/>

**Accessibility (WCAG 2.2).**
- Focus order follows reading order: <https://www.w3.org/WAI/WCAG22/Understanding/focus-order.html>
- Groups are announced with their names (1.3.1 info and relationships).
- Each control's name says which setting it changes (4.1.2).
- Targets are at least 24 px.
- Non-text contrast does not require boxes around controls; a visible focus
  indicator is still required.

**Anti-patterns:**
- Every group boxed with equal weight.
- Borders doing the job spacing should do.
- A card or a divider for every setting.
- Inconsistent chevrons.
- Nested expanders.
- An "Advanced" dumping page.
- Long pages with no subpages.

## Design (phase 1, shipped)

The shared kit lives in `modules/frontend/settings/src/components/kit/`.

| Part | Component | Role |
| --- | --- | --- |
| Page head | `settings-page-head.mesh` | Page title and subtitle. On a subpage it becomes a breadcrumb: a parent crumb button named "Back to …", then the title. |
| Hero | `settings-hero.mesh` | The page's entity: an icon tile (accent when on, neutral when off), a title, a status line, the master switch and its actions (Properties, Disconnect, Search for devices). |
| Group | `settings-group.mesh` | `role=group` named by its title. A title and description above the list, quiet header actions on the right (Scan, Make primary). The list itself is unframed by default. |
| Row | `settings-row.mesh` | One grid for every row: a 24 px icon column (kept even when empty, so text aligns), the title, the description, a value, then the control. Variants: `nav` (the whole row is a button ending in a chevron; the button is named by the title, with value and description as its accessible description), `command` (acts in place, no chevron, accent text), `stacked` (the control sits under the copy, for choice chips), `disabled`, `danger`, and expander rows with `aria-expanded`. Rules separate rows, not groups. |
| Object tile | `settings-object.mesh` | For a few rich entities (paired Bluetooth devices): icon tile, name, status and a meter (battery). A button that opens the device's subpage. |

How the pages use it:

- `prefs-page.mesh` renders `KIT_PAGES` (Wi-Fi, Bluetooth and Display as pages;
  Appearance's effects and windows sections embedded) through the kit.
  - It uses a single column, max 900 px, in source order.
  - Less-used rows marked `advanced(...)` fold behind a per-group "More
    options" row.
- Other pages keep the legacy two-lane card layout until phase 2.
- Display:
  - The canvas stage is the one framed object.
  - The four Move buttons are icon buttons under it.
  - The selected monitor gets a group headed by its name. It holds an
    orientation row with chips and the revert prompt, and a nav row to the
    monitor's detail page.
  - The primary display picker is its own row.
  - The duplicate Monitors list is gone when the canvas shows.
- Wi-Fi:
  - Hero with the radio switch, Properties and Disconnect.
  - "Available networks" with a Scan header action and signal-strength icons.
  - "Saved networks", "VPN" and "Sharing" (hotspot).
- Bluetooth:
  - Hero with power and Search.
  - "My devices" as object tiles with battery meters.
  - "Nearby devices" with in-row Pair buttons ("Pair Phone").
  - "This computer".
- Appearance: Theme, Colour, Wallpaper, "Text, icons and scale", Glass
  material, then the embedded Motion and transparency and Windows groups.
  - Nested cards are removed.
  - Mode is a segmented `radiogroup`.

Empty and unavailable states: a page without its provider shows the hero
disabled plus a short empty state with an icon. It does not show empty groups.

### Theme surface

Tokens are declared in `@mesh/glass-material` (`glass.settings.*`). Defaults
give the quiet, unframed look. Each theme tunes them in its
`@module "@mesh/glass-material"` block:

| Token | Purpose |
| --- | --- |
| `group.fill`, `group.rim`, `group.radius`, `group.shadow` | A theme can box the list (grouped-table look). |
| `group.inset`, `group.gap` | Row inset and the space between groups. |
| `group.title.size`, `.weight`, `.color`, `.spacing`, `.transform` | The group title's typography; tapedeck and paper use uppercase tracked labels. |
| `hero.tile`, `.tile.text`, `.tile.off`, `.tile.off.text` | The entity tile's on and off colours. |

Rows use `--glass-settings-divider`, `--glass-control-fill-hover` and
`--glass-settings-text-muted`. The hero and object tiles use
`--glass-settings-inset` and `--glass-settings-rim`.

How the shipped themes use this:

- Material tunes the inset, the title weight and the tonal hero tile.
- Tapedeck boxes every group as a hardware panel with dark rims, square
  corners and an orange tile.
- Paper keeps open ruled lists with uppercase labels and an ink tile.
- Liquid Glass inherits Material.

Nearly every theme extends `@mesh/material:material`, so a Material
`@module` value reaches all of them. Keep Material's settings tuning neutral.

## Phase 2

1. Flip every remaining page into `KIT_PAGES`, then delete the legacy band,
   lane and card template, `PAGE_LAYOUT` and the `.pref-*` card styles.
   - Pages: Sound, Keyboard, Mouse & Touchpad, Power, Notifications, Language &
     Time, Accessibility, Apps, Privacy & Security, Shell Layout, Modules,
     Diagnostics, Users and About.
   - About and Diagnostics become key-value groups. Power gets a battery hero.
     Sound gets an output hero with a volume slider.
2. Use sliders instead of steppers for continuous values: brightness, colour
   temperature, banner duration.
3. Give group titles a heading role once the semantic tree has one (spec 09),
   so screen readers can jump between groups.
4. Expose the kit to `mesh.settings.page` contributors so module-contributed
   pages match. One way is a `@mesh/settings-kit` library, or public parts on
   the components.
5. Decide whether Appearance's own groups (theme, colour, wallpaper) move into
   the data-driven renderer.
6. Tune more themes with distinct looks. The candidates are Amber CRT,
   Bubblegum, Zenith and Workbench.
7. Re-run the headless walkthrough at the end of phase 2:
   - keyboard-only navigation through every page;
   - hover after keyboard;
   - side-rail layouts;
   - a narrow window.

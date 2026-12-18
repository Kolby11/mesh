# Status

**Updated:** 2026-12-18

Open work lives in [`docs/BACKLOG.md`](../docs/BACKLOG.md); history and measurements live in [`log/`](log/README.md).

## Now
- **Multi-monitor placement (2026-12-18, worktree lane, not merged):** a wallpaper on every output, `shell.outputs.mode` split/primary/every and `shell.outputs.primary`, per-root `surface.output`, hotplug re-placement. Verified headless on a 3-output layout; needs a live Hyprland check on the owner's monitors. Remainder (lock UI on every output, pointer-output overlays, safe-area insets) is one backlog line.
- **Component tests (2026-12-17):** `mesh-shell test` covers 21 shipped modules (105 tests; the whole tree runs in ~19 s release). The harness has `ui:measure`, keys and typing, pixel references, a held clock for `os.time`/`Date`, every service call recorded, and runs against the checkout it is started in. Open harness gaps (bar-width host, hover/scroll input, popover content, shell-service state) are one backlog line. Lanes 2b and 6a are uncompiled WIP worktrees; domain models for workspaces, system, weather and notifications remain.
- **Template patching (2026-12-17):** keyed lists with nested keyed loops now skip unchanged items; a changed item still rebuilds (backlog: patch it in place).
- **Dynamic island (2026-12-16, worktree lane, not merged):** `@mesh/dynamic-island`, `@mesh/onyx`, `@mesh/island` and the `island` profile, after the owner's DynamicShell Quickshell island; verified headless and in a fixture test. Needs a live Hyprland check: click-through around the island, blur, workspace/audio activities (2026-12 log).
- **Live replay:** check search and visibility flags if the zero-sized Settings tab recurs on battery.

- **Agent lanes (2026-12-14/15), merged:** style scoping, contract names, locale formatters, border colours, CSS `em` gaps/`currentColor`/input height/`text-shadow`/`line-clamp`, text wrapping at `max-width`, spanning-root first measurement, effects on table reassignment, `{#x}`, exec helpers bound to the shell, theme contrast, profile-menu styling and filtering, Zenith clock panel, Settings Shell Layout previews and states, visual sweep fixes. In flight: `prop()` inside promoted popovers + module-token prop values; Settings › Modules data without the debug overlay. Release binary rebuilt 19:58 from main; the owner's live shell (started 12:36) predates all of it. None checked on live Hyprland. Agent worktrees build in their own `target/`.

Parallel lanes share one working tree; each owns its files and leaves the others' alone.

- **Profile redesigns (2026-12-13 night):** done and committed for 17 profiles plus the new prose shell; a second usability round fixed prose, pocket, tapedeck and switchyard. Gallery of all 28: https://claude.ai/artifact/PjCHWYeLC241NwgvVXUo8X. Open: profile switches sometimes leave a background surface missing (backlog); the bar at content width was the spanning-width layout fix of the 2026-12-14 core UX entry.
- **Hyprland integration (2026-12-14):** `@mesh/hyprland-config` and surface aliases landed, unit-tested only; needs a live Hyprland check (backlog). Its `glass` part now owns hyprglass (Glass shell turns it on) and `themes` holds per-theme overrides; plugin load/unload not yet run live.
- **Session lock:** `mesh.session-lock`, the `lock` surface role and `@mesh/lock-screen` landed (2026-12-14 log); needs a live Hyprland check before it is trusted as the real lock (backlog).
- **Overnight run 2026-12-13/14 (stopped by the owner, all lanes merged):** UX reports 1–5 covered all profiles; their fixes landed (focus-ring modality, outside-press popover dismissal, first-Tab geometry, child-component refs and focus, retiring-surface bindings). Open, top of the backlog: retiring zenith-bar icon lookups against the incoming chain, Zenith clock placement (design call). Nothing from tonight has been checked on live Hyprland.
- **Headless sessions:** `tools/headless-shell` is the way to run, screenshot and click a profile without touching the live desktop; `headless-shell gallery all` is the quick regression sweep across profiles.

- **Layout animation:** lay out once at the final state and animate changed nodes' painted rects; size content-measured surfaces to the start/end envelope.
  [Design](todos/pending/2026-12-09-layout-animation.md).
- **Theme conformance:** bring the shipped themes onto the shared glass and token contracts and drop tokens no module reads.
- **Liquid Glass desktop:** restyle the Glass profile after the liquid-glass desktop reference (top bar, control center, widget column).
  [Design](todos/pending/2026-12-09-liquid-glass-desktop.md).
- **Services:** desktop service data, provider preferences and the fields reference-shell widgets need.
- **Module system:** manifest, composition and preference contracts. Rethink steps 1 (`doctor --grain`) and 8 (theme `extends`, contract 1.2 material group; shipped themes now extend Material) landed 2026-12-16; step 4 domain models: audio, brightness, power, clock, Bluetooth, network and media merged 2026-12-17; workspaces, system, weather and notifications remain.
- **Compiler and authoring:** `.mesh` compilation, style lowering and authoring diagnostics.
- **Performance:** live load gates (`live_replay/load.rs`) and the fixes they drove, through 2026-12-11: wallpaper memory (mipmaps, shared small-blur copies, decoded source released at idle), element refs, deferred frame drops, state-sync fingerprints, child-surface cache, demand-driven providers stages 0–1. Thirteen providers now opt in. Next, let hidden Glass surfaces' display-only effects stop holding provider demand. See the 2026-12-10 through 2026-12-12 performance log entries. 2026-12-14 memory lane: EGL loads only the compositor GPU's vendor, idle reclaim releases images nothing draws and hidden surfaces' canvases (also after profile switches); open: radeonsi ACO decision. 2026-12-18: a debug-inspector open/close now returns to ~12 MB above the pre-open RSS (fallback-loaded fonts, CPU canvases and the SHM pool are released). 2026-12-14 second lane: clock ticks skip Taffy, shared settings schema, idle release of effect rasters and old theme caches; profile round trips now keep ~65 MB, mostly glibc retention (no per-trip leak).
- **Cleanup:** compiler warnings and dead code in unowned crates, comment hygiene, planning and link hygiene, unused tokens and i18n keys.

## Next

- Layout animation: stages 0–2 landed (in-surface boxes and promoted popups), and part of stage 4 (moved nodes replay recordings; 2026-12-14); finish stage 3 (layer-surface envelope), restore partial damage for moving boxes, and fix the regressions in the 2026-12-10 log entry. [Design](todos/pending/2026-12-09-layout-animation.md).
- Fix the warnings the cleanup lane reported in crates other lanes own, once those lanes land.
- Implement consent-managed window capture through the portal and PipeWire.
  [Design](todos/pending/2026-11-25-native-window-capture.md).
- Address independent correctness defects from the recent audit in scoped waves, prioritizing input, rendering and backend lifecycle.
- Continue the whole-codebase audit (sections 10–16) and reconcile its coverage.

## Blocked / known baselines

- D1 compound-table write tracking remains deferred pending supported runtime observation.
- NVIDIA and other compositor imports remain unchecked live.
- Default-parallel shell checks have intermittent fractional-layout and debug Surfaces assertions; isolated reruns and the complete two-thread run have passed.

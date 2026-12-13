# Status

**Updated:** 2026-12-13

Open work lives in [`docs/BACKLOG.md`](../docs/BACKLOG.md); history and measurements live in [`log/`](log/README.md).

## Now
- **Live replay:** check search and visibility flags if the zero-sized Settings tab recurs on battery.

Parallel lanes share one working tree; each owns its files and leaves the others' alone.

- **Profile redesigns (2026-12-13 night):** every profile gets its own layout and art style; amber-crt, phosphor, ledger, gruvbox-folio, paper and the new prose shell are done; drafting (cyanotype, draftboard, graphite), warm (kiln, pocket, sorbet, switchyard) and studio (tapedeck, nocturne, workbench, spool) lanes are running. The `showcase_workspaces_mount_their_localized_controls` and ledger focus-timer tests still describe the old workspace panels.
- **Glass UX fixes** from a headless click-through run in the `glass-ux` worktree; **engine fixes** for authoring defects found by the redesigns run in the `engine-fixes` worktree. Both merge into main when verified.
- **Headless sessions:** `tools/headless-shell` is the way to run, screenshot and click a profile without touching the live desktop.

- **Layout animation:** lay out once at the final state and animate changed nodes' painted rects; size content-measured surfaces to the start/end envelope.
  [Design](todos/pending/2026-12-09-layout-animation.md).
- **Theme conformance:** bring the shipped themes onto the shared glass and token contracts and drop tokens no module reads.
- **Liquid Glass desktop:** restyle the Glass profile after the liquid-glass desktop reference (top bar, control center, widget column).
  [Design](todos/pending/2026-12-09-liquid-glass-desktop.md).
- **Services:** desktop service data, provider preferences and the fields reference-shell widgets need.
- **Module system:** manifest, composition and preference contracts.
- **Compiler and authoring:** `.mesh` compilation, style lowering and authoring diagnostics.
- **Performance:** live load gates (`live_replay/load.rs`) and the fixes they drove, through 2026-12-11: wallpaper memory (mipmaps, shared small-blur copies, decoded source released at idle), element refs, deferred frame drops, state-sync fingerprints, child-surface cache, demand-driven providers stages 0–1. Thirteen providers now opt in. Next, let hidden Glass surfaces' display-only effects stop holding provider demand. See the 2026-12-10 through 2026-12-12 performance log entries.
- **Cleanup:** compiler warnings and dead code in unowned crates, comment hygiene, planning and link hygiene, unused tokens and i18n keys.

## Next

- Layout animation: stages 0–2 landed (in-surface boxes and promoted popups); finish stage 3 (layer-surface envelope), restore partial damage for moving boxes, and fix the regressions in the 2026-12-10 log entry. [Design](todos/pending/2026-12-09-layout-animation.md).
- Fix the warnings the cleanup lane reported in crates other lanes own, once those lanes land.
- Implement consent-managed window capture through the portal and PipeWire.
  [Design](todos/pending/2026-11-25-native-window-capture.md).
- Address independent correctness defects from the recent audit in scoped waves, prioritizing input, rendering and backend lifecycle.
- Continue the whole-codebase audit (sections 10–16) and reconcile its coverage.

## Blocked / known baselines

- D1 compound-table write tracking remains deferred pending supported runtime observation.
- NVIDIA and other compositor imports remain unchecked live.
- Default-parallel shell checks have intermittent fractional-layout and debug Surfaces assertions; isolated reruns and the complete two-thread run have passed.

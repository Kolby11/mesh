# Status

**Updated:** 2026-12-20

Open work lives in [`docs/BACKLOG.md`](../docs/BACKLOG.md); history and measurements live in [`log/`](log/README.md).

## Now
- **2026-12-20 backlog sweep landed (see `log/2026-12.md` & `log/performance-log.md`):**
  - Multi-monitor lock UI on every output and per-output `SafeAreaInsets` (`surface.safe_area` / `surface.work_area`, `outputs.connected`).
  - Settings kit extracted to `@mesh/settings-kit` with `AccessibilityRole::Heading` + `aria-level`, Bug A/B nested-child slot/memo fixes (workarounds removed), container-grouped visual Tab traversal, and Settings `surface.work_area` sizing + 1024×720 reserve/clamped-config stabilization.
  - `mesh.display` 1.4 disabled outputs (`monitors all`, `set_enabled`, last-output guard) + passive hotplug auto-apply via debounced `task.delay`; harness `ui:drag` + 3 Display arrangement drag tests.
  - Node-scoped script failure containment + `mesh-shell doctor --profiles [--json]` (32/32 shipped profiles passing in `h23` and `h12`) + `tools/headless-shell gallery --check`.
  - Performance gate `finalized_memo_and_selector_dependency_profile` repaired (59–62×, up from 0.68–0.70×).
  - Structural mechanics: `SH-08` closed, `UI-09` Phase 1 (`Input` caret/selection + `Slider` Home/End/Page in `mesh-core-interaction`), `RT-06` per-context budgets + heap attribution on shared frontend VM.
  - Layout Animation Stage 3 (content-measured layer-surface envelope keeping `exclusive_zone` final).
  - All 4 remaining domain models (`@mesh/workspaces`, `@mesh/system`, `@mesh/weather`, `@mesh/notifications`) written and ported across all shipped UI readers + `settings/prefs-page.mesh` ported onto `@mesh/power`, `@mesh/brightness`, `@mesh/network`, `@mesh/bluetooth`.
  - Dock-side support for Bubblegum, Ledger, Phosphor, Paper, and Zenith; Lane 1 leftovers (`@context` LSP hover, `@module` `@context` layers, live `shell.theme.context` single-revision shell test, retired `right_aligned`/`right_inset` diagnostic); non-`@mesh/` default component imports (`classify_import_target`) and named-export child-only prop refresh.
- **Live desktop check:** `target/release/mesh-shell debug render-path` confirmed running on GPU (`device 0xe281, format 0x34324241`).

## Next
- Run the full `./tools/check-performance` gate on a quiet machine to record all metrics past `finalized_memo_and_selector_dependency_profile` (including Lane 1 context overhead and named-export prop refresh).
- Live Hyprland verification of landed features: Display arrangement/orientation/profiles (`mesh.display` 1.4), `mesh-shell lock` (multi-output), `@mesh/hyprland-config` & `hyprglass` load/unload, Dynamic Island, and headless sway 1024×720 re-check for Settings.
- Layout Animation Stage 4 remainder (parent-relative painted rects + partial damage) after quiet-machine baseline confirmation.
- Consent-managed window capture through portal + PipeWire ([design](todos/pending/2026-11-25-native-window-capture.md)).
- Whole-codebase audit continuation (sections 10–16) and coverage refresh.
- Owner decisions in `todos/pending/2026-12-16-module-system-rethink.md` §8 before steps 3, 5–7, 9–14.

## Blocked / known baselines
- D1 compound-table write tracking remains deferred pending supported runtime observation.
- NVIDIA and other compositor imports remain unchecked live.
- Default-parallel shell checks have intermittent fractional-layout and debug Surfaces assertions; isolated reruns and two-thread runs pass.

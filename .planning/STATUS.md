# Status

**Updated:** 2026-12-23

Open work lives in [`docs/BACKLOG.md`](../docs/BACKLOG.md); history and measurements live in [`log/`](log/README.md).

## Now
- **Branch `work/2026-12-23-backlog` (not on `main`):** backlog fixes, slot-content patching, `@mesh/volume-mixer` and `@mesh/focus-timer` in the Glass shell, `@mesh/load-runner`, hot reloads that keep the last good source. See `log/2026-12.md`.
- **Performance:** popover lifecycle frames landed on that branch. The full `./tools/check-performance` run is still outstanding; it needs a long idle, plugged-in session.

## Next
- Merge the branch into `main`; the running shell hot-reloads modules from that checkout.
- Try the volume mixer against real PipeWire streams; only fake streams have been used.
- Live Hyprland verification of landed features: Display arrangement/orientation/profiles (`mesh.display` 1.4), `mesh-shell lock` (multi-output), `@mesh/hyprland-config` & `hyprglass` load/unload, Dynamic Island, and headless sway 1024×720 re-check for Settings.
- Layout Animation Stage 4 remainder (parent-relative painted rects + partial damage) after quiet-machine baseline confirmation.
- Consent-managed window capture through portal + PipeWire ([design](todos/pending/2026-11-25-native-window-capture.md)).
- Whole-codebase audit continuation (sections 10–16) and coverage refresh.
- Owner decisions in `todos/pending/2026-12-16-module-system-rethink.md` §8 before steps 3, 5–7, 9–14.

## Blocked / known baselines
- D1 compound-table write tracking remains deferred pending supported runtime observation.
- NVIDIA and other compositor imports remain unchecked live.
- Default-parallel shell checks have intermittent fractional-layout and debug Surfaces assertions; isolated reruns and two-thread runs pass.

# Status

**Updated:** 2026-12-24

Open work lives in [`docs/BACKLOG.md`](../docs/BACKLOG.md); history and measurements live in [`log/`](log/README.md).

## Now
- **Second wave (2026-12-24), in worktrees:** core performance items, memory/CPU/binary footprint, asset storage, audit bug fixes in the core and in the providers, wiring the new modules into compositions, `computed()` ports.
- **First wave** is on `main`; see `log/2026-12.md`. Audit findings are in the backlog, unreproduced.
- **Performance:** the full `./tools/check-performance` run is still outstanding, and its benchmark list is stale (S16-DEAD-22).

## Next
- Detect incompatible module updates and prompt for a runtime restart before activation.
- Try the volume mixer against real PipeWire streams; only fake streams have been used.
- Live Hyprland verification of landed features: Display arrangement/orientation/profiles (`mesh.display` 1.4), `mesh-shell lock` (multi-output), `@mesh/hyprland-config` & `hyprglass` load/unload, and multi-output Dynamic Island.
- Layout Animation Stage 4 remainder (parent-relative painted rects + partial damage) after quiet-machine baseline confirmation.
- Consent-managed window capture through portal + PipeWire ([design](todos/pending/2026-11-25-native-window-capture.md)).
- Whole-codebase audit: unread slices of sections 10–16 and the cross-section review.
- Owner decisions in `todos/pending/2026-12-16-module-system-rethink.md` §8 before steps 3, 5–7, 9–14.

## Blocked / known baselines
- D1 compound-table write tracking remains deferred pending supported runtime observation.
- NVIDIA and other compositor imports remain unchecked live.
- Default-parallel shell checks have intermittent fractional-layout and debug Surfaces assertions; isolated reruns and two-thread runs pass.

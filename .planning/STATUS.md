# Status

**Updated:** 2026-12-25

Open work lives in [`docs/BACKLOG.md`](../docs/BACKLOG.md); history and measurements live in [`log/`](log/README.md).

## Now
- **Third wave (2026-12-24 evening), in 16 worktrees:** island and media, Glass, volume mixer hosts, Material grid, quotes and insights, calendar and tasks, providers, overlay kit, Settings, readout shells, accessibility sweep, docs and tools, test harness, frontend runtime, render and Wayland, shell core.
- The overnight waves of 2026-12-24 are on `main`; see `log/2026-12.md` and `log/performance-log.md`.
- **Performance:** the main workload gates pass on the merged tree; the other gates of `./tools/check-performance` are outstanding, since a full run needs several GB of free disk.

## Next
- Confirm on live Hyprland: a dock moved to another side responds, Island seek slider, window maps and scrollbars.
- Detect incompatible module updates and prompt for a runtime restart before activation.
- Try the Windows XP desktop and its title bars on a physical Hyprland session.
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

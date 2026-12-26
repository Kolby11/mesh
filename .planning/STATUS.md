# Status

**Updated:** 2026-12-26

Open work lives in [`docs/BACKLOG.md`](../docs/BACKLOG.md); history and measurements live in [`log/`](log/README.md).

## Now
- **Module library:** on `main`; the public site waits for the owner to enable Pages.
- **Performance:** the main workload gates pass on the merged tree; the other gates of `./tools/check-performance` are outstanding, since a full run needs several GB of free disk.

- **Accessibility, automation, sounds, window looks, administrator dialog and component security:** landed 2026-12-26 ([log](log/2026-12.md)); checked headless only. Modules need runtime revision 2, so an older shell must be restarted into a new build.

## Next
- Owner: approve or refuse the `high` grants left out of `config/module.json` (`service.automation.consent`, `hyprctl -j animations`, `exec.stdin` for `nmcli` and `wl-copy`), and switch polkit to the MESH dialog ([guide](../docs/guides/authentication-agent.md)).
- Listen to the sound packs; try the administrator dialog, window looks and Wi-Fi passphrase entry on the live session.
- Confirm on live Hyprland: a dock moved to another side responds, Island seek slider, window maps and scrollbars.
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

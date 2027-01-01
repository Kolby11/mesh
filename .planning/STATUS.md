# Status

**Updated:** 2027-01-01

Open work lives in [`docs/BACKLOG.md`](../docs/BACKLOG.md); history and measurements live in [`log/`](log/README.md).

## Now
- Desktop integration continues in an isolated worktree. All 47 profile graphs match the earlier provider selections under a shared host preset. A private Hyprland session with GPU rendering covers title bars, the calendar, same-app window selection and output hot-plug during session lock. Grouped package review, update and rollback cover local sources and Git.
- **The live shell** was restarted on 2027-01-01 into the release build (`PID 1965620`, runtime revision 12), including `--scrollbar-gutter`, clock reactivity deadlines, outer box-shadow interior cutout, `mesh.image_thumbnail`, and migrated modules/providers ([log](log/2027-01.md)).
- **Parallel sweep:** all 24 areas of the 2026-12-30 sweep are merged on `main` ([log](log/2026-12.md), [performance log](log/performance-log.md)), including package GC (`mesh-shell gc`), running-shell health (`mesh-shell doctor --health`), manifest capability reload recovery, template XML entities, display-list paint-space reuse, and parallel test isolation. Runtime revision 10 adds `timeout_ms` to `mesh.exec`.
- Idle requests restore within the compositor session. Two independent 15 minute checks with hypridle and three dual-output restart runs passed. Revision 9 adds a shared first weekday, keyboard calendars, scrolled pointer and accessibility bounds, and a mixer that reveals the output choices.
- **Module library:** on `main`; the public site waits for the owner to enable Pages.
- **Verification** in a private nested Hyprland session covered layout and style rollback, shortcuts, text and file drops, presentation feedback and a local package registry.
- **Window previews** can use a renderer-owned GPU image with implicit or explicit synchronization. A private PipeWire server covered shared memory and hardware tests exercised GPU replay on an RX 6800.
- **Profile activation** drops dependencies used only by a blocked root. Settings keeps the latest theme choice highlighted while a write is pending.
- **Accessibility, automation, sounds, window looks, administrator dialog and component security:** landed 2026-12-26 ([log](log/2026-12.md)); checked headless only. Modules using those additions need at least revision 2, so an older shell must be restarted into a new build.

## Next
- Owner: approve or refuse the `high` grants left out of `config/module.json` (`service.automation.consent`, `hyprctl -j animations`, `exec.stdin` for `nmcli` and `wl-copy`), and switch polkit to the MESH dialog ([guide](../docs/guides/authentication-agent.md)).
- Listen to the sound packs; try the administrator dialog, window looks and Wi-Fi passphrase entry on the live session.
- Confirm on live Hyprland: a dock moved to another side responds, Island seek slider with Spotifast after pointer release, window maps and scrollbars.
- Try the Windows XP desktop and its title bars on a physical Hyprland session.
- Verify the physical mixer after the private PipeWire routing test.
- Physical multi-output layout and password verification require suitable devices and the owner.
- Verify translated subtree damage and release timings on a quiet machine. Broad display-list collection still touches descendants.
- Confirm DMA-BUF and shared-memory negotiation separately after the private portal-selected stream test.
- Continue manual review beyond the [16-section sample](codebase/audits/2026-12-26-whole-codebase/FINAL.md).
- Keep gallery shells in tree until publication is authorized.

## Blocked / known baselines
- D1 compound-table write tracking remains deferred pending supported runtime observation.
- NVIDIA and other compositor imports remain unchecked live.
- Default-parallel shell checks have intermittent fractional-layout and debug Surfaces assertions; isolated reruns and two-thread runs pass.

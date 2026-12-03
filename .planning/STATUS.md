# Status

**Updated:** 2026-12-03

Open work lives in [`docs/BACKLOG.md`](../docs/BACKLOG.md); history and measurements live in [`log/`](log/README.md).

## Now

- Repairing Wi-Fi discovery, launcher state and Settings writes to providers.

## Next

- Implement consent-managed window capture through the portal and PipeWire.
  A synthetic EGL DMA-BUF import with an acquire fence passed locally.
  [Design](todos/pending/2026-11-25-native-window-capture.md).

- Address independent correctness defects from the recent audit in scoped waves, prioritizing input, rendering and backend lifecycle. Keep shared tracking changes centralized.
- Continue the incomplete whole-codebase audit and reconcile its coverage.
- Measure performance candidates against representative workloads before changing them; tackle larger architectural features through their linked designs and dependencies.

## Blocked / known baselines

- D1 compound-table write tracking remains deferred pending supported runtime observation.
- NVIDIA and other compositor imports remain unchecked live.
- Default-parallel shell checks have intermittent fractional-layout and debug Surfaces assertions; isolated reruns and the complete two-thread run have passed.

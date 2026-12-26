# Section 14 — Wayland platform and presentation

## Scope and coverage

Scanned 50 assigned inputs. The 3 files below identify the source paths traced for this report. Source review is partial.

## Process tree

Wayland input → hit routing → invalidation → submitted buffer → compositor feedback. Timing origins travel with the submitted frame.

## Performance findings

S14-PERF-01 · Existing instrumentation gap. Commit latency alone could not correlate a displayed frame to input or service changes. Preserve the submit-time origins and accept monotonic compositor timestamps only.

## Dead code and redundancy

Keep per-surface pending origins distinct from immutable submission metadata. One mutable timestamp would misattribute late feedback.

## Logic and core mechanics

Crossing surfaces must retire the old hover path. Dropped feedback and incompatible clocks cannot supply valid latency samples.

## Existing backlog or audit overlap

The existing input-to-display attribution item is addressed at the mechanism layer. Live compositor verification remains open.

## Refuted suspicions

A newer event is not evidence that an earlier frame displayed it.

## Tests and benchmarks needed

monotonic_presentation_time_uses_display_time_and_rejects_bad_clocks, crossing_surfaces_retires_each_hover_path_once and presentation_latencies_keep_the_painted_origins_through_later_input. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-14). Paths outside this sample remain for manual review.

- `crates/core/presentation/src/wayland_surface/handlers.rs`
- `crates/core/presentation/src/global_shortcuts.rs`
- `crates/core/presentation/src/wayland_surface/transfer.rs`

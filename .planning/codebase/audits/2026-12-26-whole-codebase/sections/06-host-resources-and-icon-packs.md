# Section 06 — Host resources and icon packs

## Scope and coverage

Scanned 29 assigned inputs. The 1 files below identify the source paths traced for this report. Source review is partial.

## Process tree

Producer → bounded live slot → authorized consumer → latest_frame → close or retirement. Observers are notified outside the registry lock.

## Performance findings

The number of channels is bounded. A GPU import still needs a producer lifetime extending beyond the callback.

## Dead code and redundancy

Do not consolidate the consumer identity check into a one-time material lookup. Every draw must revalidate.

## Logic and core mechanics

No new defect confirmed in the registry. The permission boundary also applies to cross-surface exports. See section 12.

## Existing backlog or audit overlap

The earlier capture work established frame audiences. Live zero-copy capture remains open.

## Refuted suspicions

Having a frame handle alone does not grant access. A live matching consumer identity is required.

## Tests and benchmarks needed

restricted_frames_require_the_same_live_consumer_on_every_read and live_frame_owner_bounds_distinct_channels. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-06). Paths outside this sample remain for manual review.

- `crates/core/foundation/resources/src/frame.rs`

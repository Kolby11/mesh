# Section 09 — Interaction and motion

## Scope and coverage

Scanned 23 assigned inputs. The 2 files below identify the source paths traced for this report. Source review is partial.

## Process tree

Easing input → spring_eval → sampled progress. Keyboard direction → transformed candidate boxes → focused node.

## Performance findings

Directional candidates are assembled on arrow input. No idle polling change is justified.

## Dead code and redundancy

Keep shared easing arithmetic in animation. The parser and renderer call it from different layers.

## Logic and core mechanics

S09-LOGIC-01 · Confirmed, newly identified. Large finite damping cancelled the slow root to zero and could produce NaN. Use the reciprocal root form and test a billion-to-one damping parameter.

## Existing backlog or audit overlap

The spring regression covers finite authored values. Existing motion design targets remain separate.

## Refuted suspicions

The arrow handler already excludes off-viewport candidates and cross-row horizontal drift.

## Tests and benchmarks needed

springs_start_at_rest_settle_at_one_and_overshoot_only_when_underdamped. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-09). Paths outside this sample remain for manual review.

- `crates/core/ui/animation/src/easing.rs`
- `crates/core/ui/interaction/src/arrow.rs`

# Section 07 — Component language

## Scope and coverage

Scanned 19 assigned inputs. The 1 files below identify the source paths traced for this report. Source review is partial.

## Process tree

CSS easing token → parse_cubic_bezier → validated coefficients → animation evaluation.

## Performance findings

Nonfinite parameters cannot be allowed to propagate into geometry. No hot-path change was measured.

## Dead code and redundancy

Maintain one parser for both keyframes and element declarations.

## Logic and core mechanics

S07-LOGIC-01 · Confirmed, newly identified. Nonfinite coordinates including overflow literals could be accepted. Reject them while allowing valid finite vertical overshoot.

## Existing backlog or audit overlap

The nonfinite input case is additional to the existing easing coverage.

## Refuted suspicions

Overshoot itself is valid. Only horizontal coordinates have the unit interval restriction.

## Tests and benchmarks needed

cubic_bezier_rejects_nonfinite_coordinates_and_allows_overshoot. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-07). Paths outside this sample remain for manual review.

- `crates/core/ui/component/src/style.rs`

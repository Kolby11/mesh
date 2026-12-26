# Section 03 — Service contracts

## Scope and coverage

Scanned 50 assigned inputs. The 2 files below identify the source paths traced for this report. Source review is partial.

## Process tree

Schema → type and constraint compilation → snapshot validation → normalization. Compatibility compares the accepted sets.

## Performance findings

Traversal of recursive values has a depth bound. Type changes must preserve that bound.

## Dead code and redundancy

State normalization and compatibility now use the same integer rounding rules.

## Logic and core mechanics

S03-LOGIC-01 · Confirmed, newly identified. A fractional interval could admit no integer, causing repeated clamping to alternate between values. Converting large integers to floating point also concealed widening by one. Reject empty integral ranges and preserve exact integer endpoints through diff_state_constraints.

## Existing backlog or audit overlap

Constraint validation and compatibility must agree across the public service ABI.

## Refuted suspicions

The compiled array validator checks entries recursively. Empty Luau table handling is intentional.

## Tests and benchmarks needed

integer_state_bounds_preserve_precision_and_normalize_once and integer_state_bounds_detect_single_step_widening_above_f64_precision. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-03). Paths outside this sample remain for manual review.

- `crates/core/extension/service/src/contract.rs`
- `crates/core/extension/service/src/compatibility.rs`

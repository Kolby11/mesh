# Section 13 — Surface policy and configuration

## Scope and coverage

Scanned 5 assigned inputs. The 2 files below identify the source paths traced for this report. Source review is partial.

## Process tree

Manifest role → namespace validation → profile and instance placement → output selection → clamped insets. Disallowed role transitions fail before application.

## Performance findings

Output distance comparisons use integer arithmetic. No benchmark was run for many-output layouts.

## Dead code and redundancy

Validation and effective placement have separate callers. Preserve both layers when extending root editing.

## Logic and core mechanics

No new defect confirmed in validate_module_namespace or resolve_frontend_module_settings_with_props. The authentication prompt bypasses user role overrides.

## Existing backlog or audit overlap

Physical desktop orientation and multi-output checks remain open.

## Refuted suspicions

An instance override cannot promote arbitrary surface roles. edge_output uses wide intermediates and clamp_inset_pair bounds oversized reservations.

## Tests and benchmarks needed

Surface policy and surface configuration suites. Physical multi-output behavior remains unverified.. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-13). Paths outside this sample remain for manual review.

- `crates/core/surface-config/src/lib.rs`
- `crates/core/surface-policy/src/outputs.rs`

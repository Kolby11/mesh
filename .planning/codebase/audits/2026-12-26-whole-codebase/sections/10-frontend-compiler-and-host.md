# Section 10 — Frontend compiler and host

## Scope and coverage

Scanned 788 assigned inputs. The 10 files below identify the source paths traced for this report. Source review is partial.

## Process tree

Template → compiler reader counts → runtime binding index → try_patch_template_writes or structural reconciliation → retained tree. Picker metadata flows to the inspector script.

## Performance findings

A key sequence change in an inner loop still uses structural reconciliation. Repeated-row measurements are required before changing that fallback.

## Dead code and redundancy

S10-DEAD-01 · Confirmed, newly identified. Removed an unused snapshot-map update, its benchmark fixtures and a test-only popover tree walker. Production uses the node-local collapse path.

## Logic and core mechanics

S10-LOGIC-01 · Confirmed, newly identified. A matching ordinary binding could mask an unindexed structural reader for an empty or nested loop, leaving rows stale. Require reader coverage before a narrow update.

## Existing backlog or audit overlap

The existing inner-key performance entry remains open. The additional finding concerns correctness.

## Refuted suspicions

The full rebuild for changed inner keys is a remaining optimization target. Its presence does not indicate stale output.

## Tests and benchmarks needed

same_source_binding_cannot_hide_empty_or_nested_list_growth, nested_keyed_list and debug_inspector_element_details_follow_selection_and_clear. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-10). Paths outside this sample remain for manual review.

- `crates/core/frontend/compiler/src/lib.rs`
- `crates/core/frontend/runtime/src/component/template_patch.rs`
- `crates/core/frontend/runtime/src/component/runtime_tree/tree.rs`
- `crates/core/frontend/runtime/src/component/runtime_tree/tests/mod.rs`
- `crates/core/frontend/runtime/src/component/rendering/annotate.rs`
- `crates/core/frontend/runtime/src/component/shell_component/mod.rs`
- `modules/frontend/debug-inspector/src/main.mesh`
- `modules/frontend/composition-editor/src/main.mesh`
- `modules/frontend/settings/src/components/package-library.mesh`
- `modules/frontend/settings/tests/package-library.test.luau`

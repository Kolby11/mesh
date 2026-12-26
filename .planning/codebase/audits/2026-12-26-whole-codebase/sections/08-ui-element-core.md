# Section 08 — UI element core

## Scope and coverage

Scanned 63 assigned inputs. The 4 files below identify the source paths traced for this report. Source review is partial.

## Process tree

Element descriptors → style parsing → computed values → layout lowering → retained nodes. Invalid easing takes the defined fallback.

## Performance findings

No profiling evidence supports changes to layout caching here.

## Dead code and redundancy

S08-DEAD-01 · Confirmed, newly identified. Removed uncalled test helpers collect_taffy_node_map, clear_theme and resolve_embedded_references_cached after checking callers. Retained the context-aware resolver.

## Logic and core mechanics

The style parser delegates to the component easing parser. That is the appropriate validation boundary for S07-LOGIC-01.

## Existing backlog or audit overlap

This removal is restricted to privately scoped helpers with no external callers.

## Refuted suspicions

The context-aware resolver still has callers. Removing both functions would have broken scoped resolution.

## Tests and benchmarks needed

Element style, mask and layout tests, with the test crate compiled without the three removed helpers. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-08). Paths outside this sample remain for manual review.

- `crates/core/ui/elements/src/layout/lowering.rs`
- `crates/core/ui/elements/src/style/resolve/literal.rs`
- `crates/core/ui/elements/src/style/resolve/value.rs`
- `crates/core/ui/elements/src/style/parse.rs`

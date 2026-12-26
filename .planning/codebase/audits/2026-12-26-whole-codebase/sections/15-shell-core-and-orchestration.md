# Section 15 — Shell core and orchestration

## Scope and coverage

Scanned 188 assigned inputs. The 8 files below identify the source paths traced for this report. Source review is partial.

## Process tree

Contract-authorized call → generation and schema checks → candidate graph → durable worker and transaction → live activation → acknowledgment or rollback. The harness mounts the same service contracts in a private environment.

## Performance findings

Profile serialization and journaling run on the write worker when the shell is live. Candidate graph preflight still does synchronous work. Measure large installations before attempting to move it.

## Dead code and redundancy

S15-DEAD-01 · Confirmed, newly identified. Removed both unused manifest-load test variants, their DTO, an unused activation field and a test selector. Retained the active graph loader.

## Logic and core mechanics

S15-LOGIC-01 · Confirmed, newly identified. Inactive providers disappeared from the contribution index. Validate persistent preferences against the installed provider’s own schema. S15-LOGIC-02 · Confirmed, newly identified. Image comparisons could accept nonfinite ratios. Validate the range, support required references and reject symlink paths during fixture discovery and output checks.

## Existing backlog or audit overlap

The existing profile and settings work motivated the trace. Neither the fixture path issue nor inactive schema lookup is an architectural exception.

## Refuted suspicions

The public edit method needs all three grants because replay can change multiple layers. UI and domain behavior remain scripted.

## Tests and benchmarks needed

provider_setting_uses_disabled_providers_own_schema, composition_edit_previews_cancel_confirm_and_replay_across_mounts and visual_regression_limits_and_module_paths_are_enforced. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-15). Paths outside this sample remain for manual review.

- `crates/core/shell/src/shell/profile.rs`
- `crates/core/shell/src/shell/profile/editor.rs`
- `crates/core/shell/src/shell/runtime/request.rs`
- `crates/core/shell/src/shell/runtime/wayland.rs`
- `crates/core/shell/src/shell/harness/luau.rs`
- `crates/core/shell/src/shell/harness/pixels.rs`
- `crates/core/shell/src/shell/package/jobs.rs`
- `crates/core/shell/src/shell/discovery.rs`

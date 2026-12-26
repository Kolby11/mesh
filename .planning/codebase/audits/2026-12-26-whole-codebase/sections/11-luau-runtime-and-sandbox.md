# Section 11 — Luau runtime and sandbox

## Scope and coverage

Scanned 198 assigned inputs. The 7 files below identify the source paths traced for this report. Source review is partial.

## Process tree

Script environment → callbacks and tasks → service or local event delivery → cancellation, reload or drop. Backend process observation resolves exact names before attaching an exit watch.

## Performance findings

S11-PERF-01 · Confirmed retention during this change. A factory reachable through require held the environment alive across GC. Use weak context ownership. The original 64-context wave assertion remains intact.

## Dead code and redundancy

Keep the realm backstop and per-context accounting. They have separate resource owners.

## Logic and core mechanics

S11-LOGIC-01 · Confirmed, newly identified. A reload could retain scheduled tasks or subscriptions. Clearing callback tables and releasing subscriber cycles prevents delivery into a replaced environment.

## Existing backlog or audit overlap

The external-start poll remains necessary. The context-retention regression was found while adding script factories.

## Refuted suspicions

Sharing a VM does not imply shared private state. A process exit watch does not discover a future external process.

## Tests and benchmarks needed

thread_vm_reclaims_dropped_context_environments, retained_script_factories_do_not_pin_dropped_environments and backend_job_cancellation_discards_suspended_publications. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-11). Paths outside this sample remain for manual review.

- `crates/core/runtime/scripting/src/policy.rs`
- `crates/core/runtime/scripting/src/context/runtime/context.rs`
- `crates/core/runtime/scripting/src/context/runtime/collection.luau`
- `crates/core/runtime/scripting/src/context/runtime/job.luau`
- `crates/core/runtime/scripting/src/context/tests/shared_vm.rs`
- `crates/core/runtime/scripting/src/backend/process.rs`
- `modules/backend/wf-recorder/src/main.luau`

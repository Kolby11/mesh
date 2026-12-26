# Section 01 — Core foundation contracts

## Scope and coverage

Scanned 16 assigned inputs. The 3 files below identify the source paths traced for this report. Source review is partial.

## Process tree

Manifest declarations → effective grants → scoped requests. ContainedFile rejects empty and non-normal path components and opens regular files relative to the owning root.

## Performance findings

Path depth determines openat work. Bounded reads stop oversized inputs. No latency estimate was derived.

## Dead code and redundancy

Keep the separate namespace and file checks. Grants and path containment enforce different invariants.

## Logic and core mechanics

No defect confirmed in the inspected core readers. The shell harness used an independent reader. See section 15.

## Existing backlog or audit overlap

Host capability mechanisms also support the new scoped process API. Authorization is separate from UI discovery.

## Refuted suspicions

Weak path checks in the harness did not imply the same issue in ContainedFile.

## Tests and benchmarks needed

contained_reads_bound_bytes_reject_symlinks_and_never_block_on_a_fifo and process_observe_requires_an_exact_basename. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-01). Paths outside this sample remain for manual review.

- `crates/core/foundation/capability/src/lib.rs`
- `crates/core/foundation/files/src/lib.rs`
- `crates/core/foundation/config/src/lib.rs`

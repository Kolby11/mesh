# Section 16 — Developer and authoring tools

## Scope and coverage

Scanned 100 assigned inputs. The 7 files below identify the source paths traced for this report. Source review is partial.

## Process tree

CLI request → staged package plan → trust and dependency checks → publication or rollback. CI consumes test summaries and compares samples against declared limits.

## Performance findings

S16-PERF-01 · Confirmed, newly identified. Twelve malformed or empty fixture cases falsely passed the previous gate. Require a valid nonempty run, valid budgets and finite samples. The test job runs independently of the release benchmark.

## Dead code and redundancy

Contract validation belongs in core. The CLI delegates update dependency planning to the registry and signing payload creation to trust.rs.

## Logic and core mechanics

S16-LOGIC-01 · Confirmed, newly identified. read_perf retained the child output stream and temporary error file on decoder failures. Context managers close both on return and on exceptions. The failed-decode test passed again with ResourceWarning enabled.

The LSP now distinguishes backend observation from frontend library methods. Completion for mask-image covers radial gradients.

## Existing backlog or audit overlap

The existing release budgets and the independent fixture job exercise different conditions.

## Refuted suspicions

A successful fixture suite validates gate behavior. It supplies no measurements for release workloads.

## Tests and benchmarks needed

python3 tools/test-performance-gates.py, script_libraries_respect_frontend_and_provider_scope and a_library_module_updates_but_never_downgrades. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-16). Paths outside this sample remain for manual review.

- `crates/tools/cli/src/main.rs`
- `crates/tools/cli/src/update.rs`
- `crates/tools/lsp/src/knowledge/css.rs`
- `crates/tools/lsp/src/analyzer/script.rs`
- `tools/check-performance`
- `tools/test-performance-gates.py`
- `tools/profile-report`

# Section 16 — Developer and authoring tools

Reviewed 2026-12-24 at `5d79522da`. This replaces the November interim notes for this section; their findings are re-checked in [Existing backlog or audit overlap](#existing-backlog-or-audit-overlap).

## Scope and coverage

Packages `mesh-tools-cli` (`crates/tools/cli/`) and `mesh-tools-lsp` (`crates/tools/lsp/`), the VS Code extension (`editors/vscode/`), the backlog runners (`scripts/`), the performance, profiling and headless tools (`tools/`), CI workflows, and the root build inputs. The inventory holds 69 files (59 on November 6); `scripts/backlog_commit.py`, `scripts/backlog-runner-common.sh`, `scripts/tests/test_backlog_runner.py`, `tools/headless-shell`, `tools/headless-guard` and `tools/headless-input-anchor.py` are new since then.

Read-only: nothing was built or run, and no script under review was executed. Two reviewers read the CLI with the scripts, and the language server, and were stopped before finishing; the coordinator read the VS Code extension and `tools/headless-guard` and re-read every finding listed as confirmed at the cited lines. Counts for the performance gate come from a script that compares names in `tools/check-performance` and `config/performance-baseline.tsv` with the text of every `.rs` file under `crates/`.

Not reviewed: `crates/tools/lsp/src/knowledge/{tags,css}.rs` (so element, attribute and CSS-property drift against the runtime is open), `crates/tools/lsp/tests/`, `tools/profile-shell`, `tools/test-profile-report.py`, `tools/headless-input-anchor.py`, most of `tools/headless-shell` and `tools/profile-report`, `flake.nix`, the root `Cargo.toml`, and the editor JSON assets.

## Process tree

```text
mesh-shell (CLI)
  main() dispatches on argv[1]; most failures go through exit_error -> process::exit(1)
  read-only   list, services, types, theme, locale, doctor -> load_authoring_snapshot
              status, resources, config doctor -> Shell::new() (runs PackageTransaction::recover)
  IPC         debug, focus, surface, keys, ipc, lock, profile use|next
              one line out, one line back; `ok` means queued, except profile switch,
              lock and render-path, which wait for the shell loop
  packages    install, update, rollback, uninstall
              PackageTransaction::begin (package flock + control-plane lock, recovers an
              old journal) -> protect (backup, journal = Applying) -> stage -> replace_with
              -> commit (journal removed) | abort / Drop / next begin or recover (restore)
  test        run_module_tests per module; exit 1 when a test failed

mesh-tools-lsp
  did_open / did_change (full sync) -> update_document (update lock, version gate)
    module.json -> ManifestDocument | settings.json, profiles/*.json -> SettingsDocument
    | anything else -> Document (parse_component, tooling fallback)
  diagnostics computed under a registry read lock, published with the version
  initialize / did_save -> generation bump -> try_discover on a blocking worker
    -> commit_registry (stale generations discarded) -> republish open documents
  failure keeps the last good registry

tools/check-performance
  `check` runs each named test, collects MESH_PERF lines, then one awk pass compares
  them with config/performance-baseline.tsv
scripts/*-backlog-runner.sh
  pick an item from HEAD:docs/BACKLOG.md -> run the agent -> backlog_commit.py verifies
  the commit's trees -> leftover changes go in a separate commit
```

## Performance findings

### S16-PERF-22 — Unchanged Git modules are still re-staged (carried over, still present)

`crates/tools/cli/src/update.rs:521` creates each candidate with `candidate_version: String::new()`. `stage_candidate_graph` evaluates `candidate.is_unchanged()` at `:552`, and `is_unchanged` (`:128-131`) requires `candidate_version == locked.version`; the version is filled only afterwards, from the staged graph (`:470`). A Git module at its locked revision is therefore never classified unchanged at the point that chooses between copying the tree and `stage_git_revision`.

**Confidence: confirmed phase order; cost unmeasured. Recorded on November 7; related to the open `S02-PERF-001 / S02-PERF-002 / S02-PERF-004` line, which does not name it.** Decide unchanged-ness from the revision before staging. Measure `mesh-shell update --dry-run` with 1, 10 and 100 unchanged Git modules: clones and wall time.

### S16-PERF-25 — Every save rebuilds the host resource catalog for one list of pack ids

`crates/tools/lsp/src/backend.rs:117-120` refreshes the registry on `did_save` of any document. `module_registry.rs:162` calls `discover_resources`, which starts with `mesh_core_resources::discover_system_resources()` (`:313`), the host font and icon-theme scan, and (reviewer-reported, `:500-543`) resolves every declared icon requirement. The only reader of `resource_snapshot` in the server is `settings/schema.rs:33`, which takes `icon_pack_ids()`.

**Confidence: confirmed work and single consumer; time unmeasured. New (the per-keystroke part of November's S16-PERF-21 is fixed).** Compute the pack-id list alone, or reuse the catalog by `resource_revision()`, and skip the refresh when the saved file is not a manifest, settings document or module source. Measure `ModuleRegistry::try_discover` on this workspace with and without `discover_resources`, release build, repeated runs.

Reviewer-reported and not re-read: every `update` and `rollback` deep-copies the whole package state with a sync per file before it knows whether anything changed (`transaction.rs:1085-1157`, `update.rs:563-594`). Covered by the open `S02-PERF-001 / 002 / 004` line.

## Dead code and redundancy

### S16-DEAD-22 — The full performance gate names 52 benchmarks that no longer exist and expects 53 metrics nothing emits

Of the 76 names passed to `run_benchmark` in `tools/check-performance`, 52 appear in no `.rs` file under `crates/` (for example `narrow_handler_damage_beats_forced_full_repaint`, line 171; `thread_vm_handle_beats_fresh_vm_creation`, line 210; `performance_hud_native_paint_cost`, line 212). Of the 89 metrics in `config/performance-baseline.tsv`, 53 are emitted by no Rust source (for example `handler_expression_cache_speedup`, `retained_scope_speedup`). `git log` attributes the removal to `15e793170` ("Prune duplicate, wrapper, and unused benchmark tests").

Two effects:

- `run_benchmark` (`tools/check-performance:20-37`) runs `cargo test … -- <name> --ignored`, which exits 0 when the filter matches no test, so those 52 lines verify nothing and report success.
- The closing awk prints `expected one result for <metric>, saw 0` and fails for every baseline metric it did not see (`:282-286`). The full gate, which is the `regression-baseline` job in `.github/workflows/performance.yml:24`, cannot pass. `--workloads-only` is unaffected.

The 2026-12-16 performance-log entry records that the gate "stops at `finalized_memo_and_selector_dependency_profile`" and that later benchmarks "were not reached", and the backlog's "Performance gate repair" paragraph still asks for a full run; neither knows the remaining lines are stale. The 39 `--lib` filter lines all match an existing name.

**Confidence: confirmed by name comparison; the gate was not executed. New.** Remove the dead lines and baseline rows (or restore the benchmarks that still matter), and make a filter that runs zero tests a failure, as `tools/check-gpu-performance:27-30` already does. Add a `tools/test-performance-gates.py` case for the full mode; it covers `--workloads-only` only.

### S16-DEAD-23 — The VS Code extension still selects `package.json` and never selects settings documents

`editors/vscode/src/extension.ts:28-35` selects `.mesh`, backend `main.luau`, `**/module.json` and `**/package.json`. The server accepts only `module.json` as a manifest (`crates/tools/lsp/src/manifest/mod.rs:20-22`), so a `package.json` falls to the last branch of `update_document` (`backend.rs:336-343`) and is parsed as a `.mesh` component; its parse error is published as a diagnostic on the JSON file. `package.json` stopped being a manifest when legacy manifests were rejected. The selector has no entry for `settings.json` or `profiles/*.json`, which the server routes to `SettingsDocument` (`settings/mod.rs:30-45`), so settings completion and diagnostics never run in VS Code. The file watcher pattern (`:38-40`) also lists `package.json`.

**Confidence: confirmed by reading both sides; the extension was not run. New.** Drop `package.json`, add the settings and profile patterns, and have the server ignore documents it has no handler for.

### S16-DEAD-21 — Backlog runner duplication (carried over, partly fixed)

`scripts/backlog-runner-common.sh` now holds the shared loop, prompt and checks. Reviewer-reported remainder: `create_temp_dir`, `last_saved_wifi_uuid`, `recover_wifi` and the progress pipeline are still duplicated between the two launchers. Not re-read.

Smaller confirmed items: `mesh-shell --help` advertises `debug` subcommands `profiling, tab` (`main.rs:2847`) while `cmd_debug` (`:663-674`) accepts `profiling` and `render-path`, and lists `install` twice (`:2875`, `:2888`); `ModuleRegistry::refresh` (`module_registry.rs:92`) has no caller and `ModuleRegistry::discover` (`:67`) is called only from `tests/real_settings.rs:18`.

## Logic and core mechanics

Ranked by severity.

### S16-LOGIC-29 — A CLI package command that exits after protecting state leaves a journal that later reverts the user's files

`crates/tools/cli/src/main.rs:950-953`: `exit_error` prints and calls `std::process::exit(1)`, which runs no destructors, so `PackageTransaction::drop` (`crates/core/extension/module/src/package/transaction.rs:801-821`), the code that restores and closes an unfinished transaction, never runs. In `cmd_update` (`main.rs:1645-1672`):

```rust
transaction.protect_package_state(&root_path, &modules_dir)
    .unwrap_or_else(|error| exit_error(error));
...
let mut lock = MeshLock::load_or_default(&lock_path).unwrap_or_else(|error| exit_error(error));
...
let plan = update::plan_update_from_staged_graph(...).unwrap_or_else(|error| exit_error(error));
```

`protect_package_state` (`transaction.rs:657-676`) backs up the root graph, the modules directory, `mesh.lock`, `lock-history`, `profiles`, `active-profile` and the store pointer, and `protect` persists the journal as `Applying` (`:652-653`). Recovery of a `Prepared` or `Applying` journal calls `restore_journal` (`:946-951`), which removes each target and copies its backup back (`:970-991`). Recovery runs in the next `PackageTransaction::begin` and in `Shell::new()` (`crates/core/shell/src/shell/discovery.rs:1739-1741`), which `mesh-shell status`, `resources`, `config doctor` and every shell start go through.

Scenario: `mesh-shell update` fails while planning, for example offline with one Git module, and exits through `exit_error` with the journal on disk. The user then edits a module, changes a profile in Settings, or switches profile. The next shell start or package command deletes the modules directory, `profiles/` and `active-profile` and restores the copies taken before the failed update. The edits are gone without a message. `cmd_rollback` has the same shape (`main.rs:1795-1797`), and so does every other `exit_error` reached while a transaction is live; the file has 156 `exit_error` call sites.

**Confidence: high. The exit path, the journal phase and the restore were each re-read; the sequence was not executed. New.** Run the transactional part in a function that returns `Result` and abort before exiting; make recovery of a journal whose targets were never replaced a cleanup, not a restore. Test: fail planning after `protect_package_state`, change a profile file, call `PackageTransaction::recover`, assert the change survives.

### S16-LOGIC-30 — `mesh-shell rollback <not-a-number>` rolls back to the latest generation

`main.rs:1798`: `let generation = args.first().and_then(|arg| arg.parse::<u64>().ok());`. An argument that does not parse (`v3`, `--help`, `-1`) becomes `None`, which `update::rollback` treats as "most recent archived generation" (reviewer cites `update.rs:929`; not re-read). A destructive rollback runs where a usage error was due.

**Confidence: confirmed for the parse. New.** Reject an unparsable argument. Test: `rollback abc` exits non-zero and changes nothing.

### S16-LOGIC-31 — The formatter corrupts, or panics on, a quoted brace attribute with padding

`crates/tools/lsp/src/format.rs:268-272`:

```rust
let value = &line[value_start..value_end];
if is_exact_brace_expr(value) {
    out.push_str("={");
    out.push_str(value[1..value.len() - 1].trim());
```

`is_exact_brace_expr` (`:299-303`) tests `value.trim()`, but the slice is taken from the untrimmed `value`. `title=" {a}"` becomes `title={{a}`, an unbalanced expression that no longer parses; `title=" {a} "` becomes `title={{a}}`. With a leading no-break space, which `trim` removes, `value[1..]` cuts inside a two-byte character and the formatting request panics.

**Confidence: confirmed by reading; no formatting request was run. New (the neighbouring byte-as-char bug, November's S16-LOGIC-26, is fixed).** Slice the trimmed string. Test: format `title=" {a}"` and `title="\u{a0}{a}"`; assert no panic, a parsable result and idempotence.

### S16-LOGIC-32 — A template, props or style block closed on its opening line swallows the rest of the file

`format.rs:33-38`: only `BlockKind::RawScript` checks for a close on the opening line (`closes_raw_script`); every other kind enters `State::InBlock`. `is_block_close` (`:135-146`) matches only a line that starts with the closing tag. For `<template><box /></template>` on one line the state stays "in template" to the end of the file: following `<script>` and `<style>` lines are re-indented as template content and passed through `canonicalize_template_attrs`, which rewrites any `="{…}"` in script text to `={…}`, and the script formatter never runs.

**Confidence: confirmed state machine; no document was formatted. New.** Detect a same-line close for every block kind, or take block spans from the component parser as the rest of the server now does. Test: a one-line template followed by a script containing `label="{name}"`; assert the script bytes are unchanged.

### S16-LOGIC-33 — The manifest schema reports `contributes.i18n[].module` as unknown

`crates/tools/lsp/src/manifest/schema.rs:1124-1131` declares the i18n contribution as a closed object with `id`, `locale` and `path`. The runtime struct has a fourth field (`crates/core/extension/module/src/package/module_manifest.rs:2079-2088`):

```rust
/// Language-pack contributions target another module's translation
/// namespace. Module-owned catalogs omit this field.
#[serde(default)]
pub module: Option<String>,
```

`manifest_field_names` (`crates/core/extension/module/src/package/schema.rs:62-92`) has no arm for this path, so the reconciliation at `manifest/schema.rs:47` does not add it. A language pack gets "unknown property `module`" on the field that makes it a language pack. No shipped non-composition manifest uses the field, so `tests/real_manifests.rs` cannot catch it.

**Confidence: confirmed on both sides. New.** Add the contribution element paths to `manifest_field_names` so closed objects are reconciled from the serde structs. Test: a manifest with `contributes.i18n[0].module` yields no diagnostic.

### S16-LOGIC-34 — Style hover shows an unrelated prop's documentation

`crates/tools/lsp/src/hover.rs:535-543`: `prop_call_name_at` takes `before.rfind("prop(")` and the next `)` without checking that the cursor lies inside that call. After `.a { width: prop(track_width); color: red; }`, hovering `color`, `red` or anything later in the `<style>` block returns the `track_width` prop hover (reviewer: `hover_style` tries this helper first, `:95-99`; not re-read).

**Confidence: confirmed for the helper. New.** Require `offset <= after_start + close`. Test: hover `color` after a `prop()` call.

### S16-LOGIC-35 — The CLI does not understand a superseded profile switch and waits without a timeout

`main.rs:811-822` defines `ProfileSwitchAck` with `committed` and `rejected`; the shell also answers `"status": "superseded"` (`crates/core/shell/src/shell/ipc.rs:292-307`). `profile use` and `profile next` then fail to deserialize the reply and report an invalid acknowledgement. `try_send_ipc_command` and `cmd_ipc` (`main.rs:842-862`, `:864-907`) read the reply with no read timeout; only `request_session_lock` sets one (`:1872`). Profile switch and render-path replies wait for the shell loop, so a stalled shell blocks those commands indefinitely.

**Confidence: confirmed. New, low.** Add the variant and a read timeout. Test: parse a superseded line.

### Unconfirmed reviewer findings

Not re-read by the coordinator.

- Settings enums are validated against literal lists (`settings/schema.rs:157`), so the LSP rejects aliases the runtime canonicalizes (`on-demand`, `toplevel`, `csd`); settings values get no type or range validation, although core exposes `validate_object` (`crates/core/foundation/config/src/validate.rs:237`).
- `find_tag_end` (`format.rs:435-449`) honours quotes but not braces, so `title={if n > 0 …}` ends the tag early and indents every later line one level deeper.
- `mesh-shell module fork` (`main.rs:1383-1413`) writes the fork tree and the root graph without a `PackageTransaction`.
- `update --dry-run` ends with `transaction.abort()` (`main.rs:1722-1727`, re-read), and abort restores every protected target, so a dry run deletes and recreates the modules directory under a running shell's watcher.
- `mesh-shell test --filter` that matches nothing prints `0 passed, 0 failed` and exits 0 (`main.rs:2617-2678`; the exit test is `failed > 0`, re-read; whether `run_module_tests` itself rejects an empty match was not traced).
- `scripts/claude-backlog-runner.sh:295-307` tests for a usage limit after a successful turn and greps all of stderr for words such as `quota`, which can rerun a prompt whose commit already landed.
- `test_target` reads `manifest["name"]` by hand (`main.rs:2793-2800`) where `ModuleManifest::from_path` exists.
- `knowledge/mesh_api.rs` and `analyzer/script.rs:109-143` keep `service.bind`, `service.on` and `interfaces.get` rows with no API entry.

## Existing backlog or audit overlap

Status of the November interim findings, re-checked against the current source:

| ID | Status | Current code |
| --- | --- | --- |
| S16-PERF-21 Registry rediscovery on every document event | Mostly fixed | `backend.rs:101-116`: open and change no longer refresh; `:279-280` runs discovery on a blocking worker. Each save still rediscovers everything: S16-PERF-25. |
| S16-LOGIC-21 Unbounded `tab_size` | Fixed | `backend.rs:226-230` rejects `tab_size > 16`. |
| S16-PERF-22 Unchanged Git candidates re-staged | Still present | See above. |
| S16-LOGIC-22 `lock verify` hides digest errors | Fixed | `update.rs:1085-1106` returns `VerificationOutcome::Error`. |
| S16-LOGIC-23 Multibyte split in completion | Fixed | `analyzer/mod.rs:56` and `json/complete.rs:124-125` advance by `len_utf8()`. |
| S16-LOGIC-24 Raw block lookup | Fixed per reviewer | `document.rs:173-180` reads the parser's block spans; not re-read. |
| S16-LOGIC-25 Attribute completion offers script state | Fixed | `analyzer/template.rs:90-104` completes declared props; script members only as event callbacks. |
| S16-LOGIC-26 Formatter corrupts non-ASCII | Fixed | `format.rs:279-281` copies whole characters. S16-LOGIC-31 is the remaining slice bug beside it. |
| S16-PERF-23 Semantic-token coordinates rescan | Fixed | `semantic_tokens.rs:555-557` uses a line index. |
| S16-LOGIC-27 Runner validates the worktree | Fixed per reviewer | `scripts/backlog_commit.py:30-48` compares the commit's trees; not re-read. |
| S16-LOGIC-28 Failed perf decoding reported as zero CPU | Fixed | `tools/profile-report:124-146` returns the failure reason with the samples. |
| S16-PERF-24 Per-window sample rescans | Not re-checked | |
| S16-DEAD-21 Duplicated runner policy | Partly fixed | See above. |
| Diagnostics after close | Guarded | Close, update and refresh publication hold `document_update_lock` (`backend.rs:124`, `289`, `319`). |

Open backlog lines this section does not restate: `S02-PERF-001 / 002 / 004` (package and Git preparation), `S02-PERF-003` (authoring refresh hashing), `S03-DEAD-001 / 003` (compiled contracts as the LSP's source), `S07-PERF-001 / 002 / S07-DEAD-002` (shared lexical and CSS lowering between runtime and tooling), "Click headless controls by accessible name", the component test harness remainder, and the keybind CLI items.

## Refuted suspicions

- UTF-16 conversion: `position_to_offset` and `offset_to_position` (`util.rs:116-172`) clamp past the end of a line or file and do not split a surrogate pair or a UTF-8 character.
- Stale registry publication: blocked by the generation check under the refresh mutex (`backend.rs:270-273`, `310-315`).
- Locks across awaits: read guards are dropped before `publish_diagnostics`; only the update mutex is held across it, by design.
- A failed `commit()` cannot leave package state half applied: `commit` consumes the transaction and `Drop` restores. The leak in S16-LOGIC-29 exists only because `process::exit` skips `Drop`.
- Module ids in update and rollback cannot traverse paths: `installed_module_path` goes through `ModuleId::parse` and `contained_path`.
- `rm -rf` with an empty variable in the runners: both traps test `[[ -n "$TMP_DIR" ]]` and pass `--`.
- `mesh.keybinds` flagged as unknown is intended: core filters it from the editor field names (`package/schema.rs:95-99`).
- `tools/headless-shell` isolates its session: `session_env` (`:187-201`) replaces `XDG_RUNTIME_DIR`, `WAYLAND_DISPLAY`, `SWAYSOCK`, `MESH_IPC_SOCKET` and both D-Bus addresses and unsets the Hyprland and niri variables. Only that function was read.
- Git option injection through a source or ref beginning with `-` (`transaction.rs:557-575`, `update.rs:333-336`) was not confirmed: the value comes from the user's own argument or the lock.

## Tests and benchmarks needed

S16-LOGIC-29 needs a fixture that fails planning after `protect_package_state` and asserts later edits survive recovery; it is the one finding here that can lose user data. S16-DEAD-22 needs a full-mode case in `tools/test-performance-gates.py` and a zero-tests-matched failure. S16-LOGIC-31 and S16-LOGIC-32 need formatter tests through the document-formatting entry point with an idempotence assertion. S16-LOGIC-33 needs a schema test that derives closed-object keys from the serde structs, since the shipped-manifest tests only see keys some shipped file uses. Measurements: S16-PERF-22 and S16-PERF-25 as described, release builds, ranges over repeated runs.

## File coverage

Read in full by a reviewer or the coordinator (40 files): `crates/tools/cli/src/main.rs`; in `crates/tools/lsp/src/`: `backend.rs`, `document.rs`, `util.rs`, `definition.rs`, `hover.rs`, `diagnostics.rs`, `format.rs`, `semantic_tokens.rs`, `module_registry.rs`, `lib.rs`, `main.rs`, `analyzer/{mod,script,style,template}.rs`, `json/{mod,cursor,complete,hover,diagnostics,schema}.rs`, `manifest/{mod,schema}.rs`, `settings/{mod,schema,parts}.rs`, `knowledge/mesh_api.rs`; `editors/vscode/src/extension.ts`; `scripts/{backlog_commit.py,backlog-runner-common.sh,claude-backlog-runner.sh,claude-backlog-runner.schema.json}`, `scripts/tests/test_backlog_runner.py`; `tools/{check-performance,check-gpu-performance,test-performance-gates.py,headless-guard}`; `.github/workflows/{performance,scrolling}.yml`.

Partial (5): `crates/tools/cli/src/update.rs` (lines 1-1330, all production code), `scripts/codex-backlog-runner.sh` (78-397), `tools/profile-report` (118-175), `tools/headless-shell` (170-200 and a grep of its environment and kill handling), `editors/vscode/package.json` (activation events).

Unread (24): `crates/tools/lsp/src/knowledge/{tags,css,mod}.rs`, `crates/tools/lsp/tests/{real_manifests,real_settings}.rs`, `crates/tools/lsp/{Cargo.toml,README.md}`, `crates/tools/cli/{Cargo.toml,build.rs}`, `editors/vscode/{.gitignore,.vscodeignore,README.md,language-configuration.json,package-lock.json,tsconfig.json}`, `editors/vscode/syntaxes/mesh.tmLanguage.json`, `scripts/codex-backlog-runner.schema.json`, `tools/{profile-shell,test-profile-report.py,headless-input-anchor.py}`, `.vscode/settings.json`, `Cargo.toml`, `flake.nix`, `opencode.json`.

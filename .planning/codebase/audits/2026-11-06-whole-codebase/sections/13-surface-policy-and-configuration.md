# Section 13 — Surface policy and configuration

## Scope and coverage

Reviewed 2026-12-24 against commit `5d79522da`. This report replaces the
2026-11-07 interim text (kept in git history) and carries its findings'
status forward.

Read-only: no builds, tests or benchmarks ran. The section holds five tracked
files; `surface-policy/src/outputs.rs` (858 lines, the output-placement
resolver) is new since the inventory. Production code in both crates was read
except the settings validator; embedded tests were mostly not. The shell
caller of the resolver (`shell/src/shell/output_placement.rs`) and the
presentation consumers of the policy diff were traced. A parallel reviewer
was started and cut off before reporting; nothing here rests on its work.

## Process tree

Manifest `mesh.surface` → `surface_layout_from_manifest` (core defaults under
declared values) → `validate_module_namespace` drops unusable stored values
and rejects role changes the declaration does not allow →
`resolve_frontend_module_settings_with_props` layers the sparse user namespace
→ `SurfaceLayoutSettings::policy_snapshot` → `SurfacePolicyPatch::between` and
`SurfacePolicyCompiler::compile` → `FrontendModuleSettingsState`. The frontend
runtime keeps its own `SurfacePolicyGenerator` per component and re-revisions
the snapshot. Presentation lowers its `SurfaceConfig` into the same snapshot
type and classifies a change with `SurfacePolicySnapshot::diff`
(recreate / configure / input region / measure / visibility).

Output placement is separate: once per loop turn the shell hashes outputs
revision, `shell.outputs`, the input output, lock state and each root's
placement hint; on a change it calls `resolve_output_placement` per root,
moves the root's own instance to the first returned output and mounts or
retires `<root>@<connector>` instances for the rest.

## Performance findings

No new measured cost. The interim note stands: a fresh `SurfacePolicyCompiler`
per resolution (`surface-config/src/lib.rs:414`) and a linear prop-definition
search, both unmeasured and both under backlog **S13-PERF-001/002**.
`Shell::output_placement_key` (`output_placement.rs:88-108`) runs every loop
turn and clones the input output's connector name
(`presentation_engine.input_output()` returns `Option<String>`); the backlog
already carries the same pattern for backdrop eligibility
(`backdrop_eligibility_turn_cost`), so it is not listed again.

## Dead code and redundancy

- **S13-DEAD-31 — The transition-plan and effective-policy products have no
  production reader. Confirmed.** Repository-wide, the only field of
  `EffectiveSurfacePolicy` read outside tests is `.snapshot`
  (`frontend/runtime/src/component.rs:1612`). Unread outside tests:
  `EffectiveSurfacePolicy::{contract, overrides, provenance, diagnostics}`,
  `FrontendModuleSettingsState::declared_policy`, `SurfacePolicyProvenance`
  and `SurfacePolicyValueSource`, `SurfacePolicyCompiler::plan`,
  `SurfacePolicyDiff::transition_plan`, `SurfaceConfig::transition_plan`
  (`presentation/.../backend/config.rs:522-530`), and the whole
  `SurfaceTransitionPlan` with its five enums (`SurfaceTransitionAction`,
  `SurfaceChildTransition`, `SurfaceFocusTransition`, `SurfaceInputTransition`,
  `SurfacePresentationTransition`; `surface-policy/src/lib.rs:570-710`).
  Shell and presentation act on `SurfacePolicyDiff::{change,
  requires_recreation, requires_fresh_configure}` directly. The compiler's doc
  says "One compiler belongs to one live surface, which gives it a stable
  revision stream", but resolution builds `SurfacePolicyCompiler::new()` each
  time (`surface-config/src/lib.rs:414`), so its revision is always 1 and the
  runtime's own generator assigns the real one. Either make the plan the thing
  the shell executes (child, focus and input effects are currently decided by
  hand at each call site) or delete the plan, provenance and compiler and keep
  `between` + `diff` + the generator. Before removal: `rg` the names across
  `crates/` and `tools/`, then the surface-config and presentation config
  tests. Related to backlog S13-PERF-001/002, which wants this product
  *used*; the evidence that it is currently unused is new.

- **S13-DEAD-32 — Two role-change predicates have drifted. Confirmed; not
  reachable today.** `surface_role_change_allowed`
  (`surface-config/src/lib.rs:202-213`) forbids any move into or out of
  `Lock`. `DeclaredSurfaceContract::role_change_allowed`
  (`surface-policy/src/lib.rs:313-315`) is `self.snapshot.role == requested ||
  self.promotable` and would let a promotable layer become a lock surface.
  The validator applies the strict one first (`surface-config/src/lib.rs:841`)
  and the request path uses it too (`shell/.../request.rs:3088`,
  `runtime/.../shell_component/mod.rs:1403,1713`), so the lax one never sees
  such a request, and the diagnostic it would emit is never read (S13-DEAD-31).
  Keep one predicate, in the policy crate, with the lock rule.

- **S13-DEAD-33 — The `*_is_listed` guards do not guard the value lists.**
  The comment at `surface-config/src/lib.rs:660-664` says they "turn adding a
  variant into a compile error until its value list is updated". Each is an
  exhaustive `match` over the enum that returns `true`; a new variant breaks
  the guard function itself, and fixing it does not touch
  `SURFACE_ROLE_VALUES` and friends in `mesh-core-module`. Low value: either
  make the lists derive from the enums or drop the guards and the comment.

## Logic and core mechanics

- **S13-LOGIC-31 — A hidden on-demand root with `output: "every"` remounts an
  output instance every time the user's active output changes. Confirmed
  source path; cost unmeasured.** For a `Floating` root the split home is the
  active output (`outputs.rs:323-327`, `Floating => active_index.unwrap_or(primary)`),
  and `OutputOverride::Every` returns `everywhere(split_home)` (`:339-342`),
  whose first element is the home. While the root is hidden the shell passes
  the input output as `active` (`output_placement.rs:270-273`), and that
  output is part of the placement key (`:93`). With outputs A and B and the
  pointer entering a MESH surface on B: the placement turns from `[A, B]` to
  `[B, A]`; the root's own instance moves to B (`:288-298`), `<root>@B` is
  retired (`:331-339`) and `<root>@A` is mounted from scratch
  (`mount_output_instance`: component construction, mount, locale, service
  seeding). `@mesh/monitor-identify` ships exactly this shape
  (`modules/frontend/monitor-identify/module.json`: `"output": "every"`,
  `"visible_on_start": false`, overlay layer). The comment at
  `outputs.rs:321-322` states the intent the code misses here: "so changing
  the mode does not move its own instance". Recommendation: when a root is
  shown on every output its home should not depend on the active output (use
  the primary, or keep the current home while it is still connected). Test:
  testing backend with two outputs, `testing_set_input_output` toggled while
  the root is hidden, assert no component is retired or mounted. Benchmark
  only if the fix is contested: mount count and turn time per toggle. New.

Interim findings re-verified as fixed:

| Interim ID | Status | Evidence |
| --- | --- | --- |
| S13-LOGIC-21 `center` missing from policy identity and role metadata | Fixed | `SurfacePolicySnapshot.center` (`surface-policy/src/lib.rs:206`); `layer_geometry_changed` compares it for left/right rails that do not span (`:773-778`); both lowerings set it (`surface-config/src/lib.rs:103`, `presentation/.../config.rs:471`); role metadata has a `center` row (`surface-policy/src/lib.rs:107`) and the manifest presence check covers it (`module/src/manifest/model.rs:971`) |
| S13-LOGIC-22 `between` cannot clear an optional value | Fixed | Optional snapshot fields are `Option<Option<_>>` in the patch (`surface-policy/src/lib.rs:330-339`) and `between` emits `Some(None)` for a cleared value (`:357-369`) |

## Existing backlog or audit overlap

Backlog S13-PERF-001/002 covers compiling policy by revision and field-group
diffs. The backlog's live-Hyprland verification items for display arrangement
and display profiles concern behaviour this source review cannot confirm.

## Refuted suspicions

- A stored `"role": "lock"` cannot turn a root into a lock surface:
  `surface_role_change_allowed` rejects it before the layout is touched.
- `SurfacePolicyPatch` has no `output` field, but none is needed: the settings
  snapshot always carries `output: None` (`surface-config/src/lib.rs:128`) and
  the connector is added by the shell when it builds the `SurfaceConfig`; the
  diff recreates a layer or lock surface when it changes
  (`surface-policy/src/lib.rs:737-752`).
- A layer change that alters several classes at once is not half-applied: the
  diff returns only the most destructive class, but `SurfaceEntry::apply_config`
  re-sends the whole protocol state whenever any wire value or the keyboard
  mode differs (`presentation/.../backend/entry.rs:669-685`).
- The resolver's geometry arithmetic is widened to `i64`/`i128` and the
  inset clamp to `u128` (`outputs.rs:32-52`, `:86-98`, `:289-296`); no overflow
  path was found. Zero outputs returns an empty placement (`:309-311`); a
  missing named connector falls back to the mode and is reported once
  (`:349-357`, `output_placement.rs:361-398`).
- A hot-plugged output while locked is covered: the lock class ignores mode
  and overrides and returns every output (`outputs.rs:317-322`), and the
  outputs revision is part of the placement key.

## Tests and benchmarks needed

The two-output hidden-root regression for S13-LOGIC-31. A compile check after
deleting or adopting the plan types (S13-DEAD-31). None ran.

## File coverage

- `crates/core/surface-policy/Cargo.toml` — read.
- `crates/core/surface-policy/src/lib.rs` — production code 170-940 read;
  lines 1-170 (role field metadata) searched only; tests 940-1221 unread.
- `crates/core/surface-policy/src/outputs.rs` — production code 1-362 read in
  full; tests read to 470, the rest unread.
- `crates/core/surface-config/Cargo.toml` — unread.
- `crates/core/surface-config/src/lib.rs` — 60-135, 186-425 and 560-760 read;
  the settings and prop validator (425-560, 760-1000) and tests (1000-1922)
  unread.

Traced outside the section: `shell/src/shell/output_placement.rs` (20-541),
presentation `backend/config.rs` (425-560), `backend/entry.rs` (600-800),
`backend/surfaces.rs` (200-400). The validator and the embedded tests still
owe a read before this section is complete.

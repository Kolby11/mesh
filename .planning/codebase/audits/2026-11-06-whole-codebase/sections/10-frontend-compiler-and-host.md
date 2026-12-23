# Section 10 — Frontend compiler and host

## Scope and coverage

Status pass of 2026-12-24 against commit `5d79522da`, replacing the November interim text (kept in git at `9077d2320`). Read-only: no builds, tests or source changes.

**This section is still partial.** The section has grown from 206 to 524 files (about 180,000 lines): the host gained `virtual_list.rs`, `layout_animation.rs`, `error_placeholder.rs`, `input/deferred_focus.rs`, `preview.rs` and their tests, and `modules/frontend` now holds 279 `.mesh` and 93 `.luau` files. Four reviewers were assigned (compiler and ABI, host lifecycle, host frame and input, frontend modules); all four were cut off by a usage limit and returned nothing. What this pass delivers is narrower:

- every November finding re-checked against the current source and the November and December logs, with its status below;
- a first read of four of the new host files;
- one new confirmed finding and two small ones.

The compiler crate, the ABI and shell-adapter crates, `shell_component/`, `rendering/`, `layout_animation.rs` and the frontend modules did not get a three-layer review at this revision. See File coverage.

## Process tree

Module manifests and `.mesh` sources compile into `CompiledFrontendModule` records in the shared frontend catalog. A root instance adopts a compilation, resolves grants and settings, creates script runtimes per component instance, and builds or patches a widget tree. Annotation, style, layout, semantics, the retained display list, resource preparation and frame publication follow. Structural finalization retires keyed instances that left the tree (`component/runtime.rs:368`). Source reload replaces each affected root's runtime and keeps the previous one if initialization fails. Windowed lists choose their built range from the laid-out tree after each structural frame (`component/virtual_list.rs:37`).

## Performance findings

### S10-PERF-32 — The windowed-list pitch cache never forgets a list

`PitchCache.lists` maps a list identity to its measured item pitches (`component/virtual_list.rs:86–100`). `choose_variable` inserts with `cache.lists.entry(meta.list_id.to_owned()).or_default()` (`:351`) and allocates `vec![0.0; meta.total]` (`:353–358`). Nothing removes an entry: the only other uses of `virtual_pitches` are its declaration and default (`component.rs:1485`, `:1918`) and the call at `virtual_list.rs:41`. A list identity is `<instance key>#…`, and keyed instance keys include authored item ids, so lists inside keyed children that come and go leave their vectors behind for the life of the surface; `retire_unrendered_keyed_instances` (`component/runtime.rs:368–425`) clears memo, callbacks, slots and interned keys but not this map. Source reload does not clear it either.

Two side effects follow from the same line. `variable` is `cache.lists.contains_key(…)` (`:264`), so a list that was once uneven stays in variable mode after its length changes, although the type's comment says it "stays in it until its length changes" (`:83–85`). And a list whose `total` changes on every keystroke (a filtered launcher) reallocates and re-measures the whole vector each time.

**Confidence: confirmed by source; growth and cost unmeasured.** Drop entries for list ids absent from the walk (the walk already visits every windowed list) and on retirement and reload; decide whether a length change should leave variable mode and make the comment match. Workload: rotate 1,000 keyed children that each hold an uneven windowed list and record map size and bytes; type through a 2,000-row uneven list and count vector allocations. Related to the backlog's variable-height measurement item, which does not cover retention.

### November performance findings still open

Each was re-read at the cited lines. None is measured; all overlap the backlog's change-proportional pipeline or `S10-PERF-001/002/003`.

- **S10-PERF-21** (appearance change rebuilds every root's tree): open and already a backlog item with measurements ("A theme switch rebuilds every surface's tree").
- **S10-PERF-24** (sparse writes scan the runtime map): open. `template_patch.rs:249–262` iterates every runtime and linearly searches `instance_keys`; a per-runtime dirty check now skips clean ones early.
- **S10-PERF-25** (checked-control patches find part hosts by walking the tree): open (`rendering/mod.rs:99–111`).
- **S10-PERF-27** (binding lowering repeats at render time): open. `render/mod.rs:1206` still calls `lower_value_bindings`, as do `lib.rs:270`, `:484` and `compile.rs:935`.
- **S10-PERF-29** (Appearance page recomputes every projection in one effect): open. The effect at `settings/src/components/appearance-page.mesh:786` still calls `sync_system_resources`, `sync_theme` and `sync_glass` together.
- **S10-PERF-30** (binding-neighbour search rebuilds the edge list): open (`component/runtime.rs:1850–1891`; `has_binding_neighbors` still computes the full neighbour list to answer a boolean).
- **S10-PERF-31** (shortcut dispatch recomputes the modal scope per subscriber): open (`input/keyboard.rs:770–774`).
- **S10-PERF-23** (local component lookup): reduced. `local_components` now stores `Arc<ComponentFile>` (`compiler/src/lib.rs:542–543`), so the AST clone is gone; the lookup still scans every scoped key and formats the owner path per key (`:726–730`).
- **S10-PERF-26** (catalog preparation rereads overlapping sources): not re-read. The 2026-11-07 "Compilation source identity" and 2026-11-08 "Graph load memoizes tree digests and component parses" entries changed this path; treat the November text as superseded until someone rereads `catalog.rs`.

## Dead code and redundancy

- **S10-DEAD-02:** `UiTag::{List, ListItem, Separator, Spacer, Toggle}` still have no constructor anywhere under `crates/` (only their `=> "…"` arms in `compiler/src/tags.rs:56–59`). Public variants; removal needs an API decision. Open.
- **S10-DEAD-03:** `RuntimeGenerationIndex::register` and `sync` are line-for-line identical (`generation.rs:92–111`, `:113–132`). Keep both names over one body. Open.
- **S10-DEAD-04:** the compiler's `props_settings_schema` wrapper (`render/style_context.rs:218–220`) is used only by `render/tests/styles.rs`; production calls `mesh_core_component::props_settings_schema` directly (`shell/src/shell/profile.rs:1900`). Open.
- **S10-DEAD-05** (three structural JSON hashers): not re-read.

## Logic and core mechanics

### S10-LOGIC-26 — Glass preview drag is overwritten by the projection that reads it (still open)

With no stored strength tokens, `sync_glass` calls `show_glass("theme", glass_blur, glass_liquid)` (`settings/src/components/appearance-page.mesh:744–751`), reading the two members the drag handlers write (`:781–782`). It runs inside the effect at `:786` (call at `:808`), so a drag re-runs the effect, which sets `glass_style` back to `"theme"` before release. The slider value survives because the effect writes back what it read; the visible result is the style marker flipping from Custom to Theme during the drag.

**Confidence: high from source; not run.** Keep drag preview state out of the stored-token projection. Low severity.

### Small items from the new files

- `settle_deferred_script_focus` takes the deferred request before checking `last_tree` (`input/deferred_focus.rs:113–119`): if the tree is absent at that moment the held key inputs are dropped, not replayed. Whether a deferred request can coexist with an absent tree was not traced; unconfirmed.
- `PreviewExpressionEvaluator` evaluates template expressions with real Luau and no capabilities (`preview.rs:17–39`), so the November note that the production preview "returns null without a real evaluator" is out of date. It skips state members whose value is null (`:33`), so an expression that tests a member against `nil` sees an undefined global, which is the same thing in Luau.

## Status of the November findings

| ID | Finding | Status at `5d79522da` |
| --- | --- | --- |
| S10-PERF-21 | Appearance changes rebuild authored trees | Open; in backlog with measurements |
| S10-PERF-22 | Frame publication rebuilds the observation summary | Fixed: cached by observation token (`component.rs:2042–2051`) |
| S10-PERF-23 | Local resolution clones the AST | Reduced: `Arc` clone; key scan remains |
| S10-PERF-24, -25, -27, -29, -30, -31 | See above | Open |
| S10-PERF-26 | Catalog preparation rereads sources | Not re-read; path changed in November |
| S10-PERF-28 | Unique-key churn retained absent runtimes | Fixed for keyed instances: `retire_unrendered_keyed_instances` runs `unmount`, drops the runtime, memo, callbacks, slots and interned key (`component/runtime.rs:368–425`, called from `shell_component/mod.rs:3684`). Unkeyed conditional children keep their runtime, which may be intended |
| S10-DEAD-01 | Forward node-to-field map was test-only | Fixed: only the reverse index remains (`service_deps.rs:6–11`) |
| S10-DEAD-02, -03, -04 | See above | Open |
| S10-DEAD-05 | Three JSON hashers | Not re-read |
| S10-DEAD-06 | `audio-page` published unused labels | Gone: `audio-page.mesh` no longer defines them; `volume-mixer` uses a per-row `mute_label` that the template reads |
| S10-LOGIC-21 | Shared-module reload retired a sibling root | Fixed per 2026-11-07 log ("Preserve sibling roots on source reload"); not re-read |
| S10-LOGIC-22 | Tooltip offsets compounded the shell scale | Fixed: each projection restarts from unscaled settings (`shell_component/internals.rs:69–84`, `:126–134`) |
| S10-LOGIC-23, -24 | Glass-bar scroll payload, battery rescale | Fixed per 2026-11-11 log |
| S10-LOGIC-25 | Cross-slot move split across writes | Fixed: `mesh.composition.apply_node_slots` (`composition-editor/src/main.mesh:350`; 2026-12 log) |
| S10-LOGIC-26 | Glass preview overwritten | Open (above) |
| S10-LOGIC-27 | Runtime revision reset to zero | Fixed: `rebuild` and `clear` no longer touch `next_subtree_generation` (`generation.rs:183–202`) |
| S10-LOGIC-28 | Failed focus transfer cleared the source | Fixed per 2026-11-07 log; not re-read |
| S10-LOGIC-29 | Commit-only IME edit did not repaint | Fixed per 2026-11-07 log; not re-read |
| S10-LOGIC-30 | Overrides could take native control keys | Fixed: `unsafe_override_reason` checks the configured activation and slider keys (`input/keyboard.rs:1279–1301`) |
| Focus callback consistency | Direct focus assignment skips blur/focus handlers on transfer | Not re-read |

## Existing backlog or audit overlap

- Theme-switch rebuild, change-proportional frames, observation narrowing: backlog "Change-proportional frame pipeline", Performance, and `S10-PERF-001/002/003`.
- Variable-height windowed lists: backlog Performance (measurement of 2,000 and 20,000 rows); S10-PERF-32 adds retention.
- Appearance latency: backlog "Measure end-to-end theme, font-family and size changes".
- Quarantine recovery losing root surface styles, the compact failure card, and hot reload after a manifest gains an interface are already backlog items and were not re-examined.

## Refuted suspicions

- Churn through unique keyed children growing runtime, memo and interned-key state without bound: refuted for keyed instances at this revision (S10-PERF-28 row above).
- The error placeholder leaking technical detail or escaping its host: the card shows a summarised cause, and every node carries the placeholder mark that re-applies its size bounds (`error_placeholder.rs:119–155`). Its height in fixed-height hosts is a known backlog item.
- Deferred script focus swallowing keys indefinitely: held input is capped at 64 events and 300 ms (`deferred_focus.rs:6–8`, `:66`, `:107`).
- Preview evaluation reaching services: the context is created with an empty capability set and the component script does not run (`preview.rs:27–31`).
- The November refutations (parsed-component cache identity, contribution fingerprints, conditional catalog publication, numeric JSON hashes) were not re-checked and stand as November evidence.

## Tests and benchmarks needed

- S10-PERF-32: pitch-cache size after rotating 1,000 keyed children with uneven lists; allocation count while filtering a 2,000-row uneven list; a regression that a retired list's entry is gone.
- S10-LOGIC-26: handler-to-paint test of a glass drag with and without stored tokens, asserting the style marker.
- For the open November performance items, the workloads stated in the November text still apply (1/100/1,000 instances or bindings, counting visits and allocations).

## File coverage

Of 524 current files. "Full" means every line was read in this pass.

| Area | Files | This pass |
| --- | ---: | --- |
| `runtime/src/preview.rs`, `component/input/deferred_focus.rs`, `component/error_placeholder.rs` | 3 | Full |
| `component/virtual_list.rs` | 1 | Lines 1–217, 256–270, 339–372; selection arithmetic (218–652) and tests not read |
| `generation.rs`, `service_deps.rs` | 2 | Full |
| `component/runtime.rs` | 1 | Lines 325–470, 1850–1901 |
| `component.rs`, `component/template_patch.rs`, `component/rendering/mod.rs`, `component/shell_component/internals.rs`, `component/shell_component/mod.rs`, `component/input/keyboard.rs` | 6 | The cited ranges only |
| `compiler/src/lib.rs`, `tags.rs`, `render/style_context.rs`, `render/mod.rs` | 4 | The cited ranges only |
| `modules/frontend/settings/src/components/appearance-page.mesh`, `composition-editor/src/main.mesh` | 2 | The cited ranges only |
| `component/layout_animation.rs`, `shell_component/child_surface/`, `rendering/annotate.rs`, `animation.rs`, `tooltip.rs`, `disclosure.rs`, `interaction_state.rs`, `composition.rs`, `memo.rs`, `catalog.rs`, `service.rs` | — | Not read at this revision |
| `compiler/src/compile.rs`, `bindings.rs`, `style.rs`, `accessibility.rs`, `render/elements.rs`, `render/expr_eval.rs`, ABI and shell-adapter crates | — | Not read at this revision |
| `modules/frontend/**` other than the two files above (about 370 sources) | — | Not read |
| Host and compiler tests | — | Not read |

Coverage rows for `00-coverage.md`: section 10 is 524 assigned; 5 full and 14 partial at `5d79522da`; the November reads (24 full / 46 partial of the then 206) stand as historical evidence. The three review layers remain open for the compiler, ABI, shell adapter, frame and input machinery, and the frontend modules.

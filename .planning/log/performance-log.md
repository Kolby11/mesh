# MESH Performance Log

## 2026-12-18 — Appearance crossfade cost (theme/mode switch)

`worktree-agent-a7f162796f0d83501` · area: appearance switches, presentation

New behavior, measured so later work has a baseline. A settings commit that
changes the theme, mode, tokens, font family, icon pack or wallpaper keeps each
visible surface's last frame and mixes it into the following frames; each mixed
frame repaints the whole surface from the retained display list (no tree
rebuild) and presents full damage.

Release (`mesh-cargo build --release`), headless sway 1920x1080 scale 1,
`glass` profile on the GPU path (`shell:render_path` = gpu), mode toggled
light/dark by rewriting the shared `settings.json` (settings reload path), 1.5 s
settle between switches, process CPU (utime+stime) over the 1.2 s after the
write, RSS sampled every 5 ms. Ten switches each:

| | CPU per switch | RSS during the switch |
| --- | --- | --- |
| fade off (`shell.motion.reduced`) | 720–900 ms | +0.4–2.3 MB, kept |
| fade on (180 ms default) | 860–1000 ms | +13–22 MB peak, back to the pre-switch level by the next switch (heap reclaim is scheduled when a fade ends) |

So the fade costs about +150 ms of process CPU per Glass switch, spread over
the shell and GPU-worker threads (several surfaces, wallpaper included, fully
repainted at frame rate for 180 ms). On the GPU path the retained frame is an
`Arc` of the last scene, so the snapshot itself allocates nothing; the RSS peak
is the repaint frames' recordings. On the CPU path each surface also copies
its pixels (`w·h·4`; 8.3 MB for a 1920x1080 surface) until the fade ends.
Glass's liquid-glass theme has one mode, so these switches change no pixels:
the numbers are the mechanism's cost, not the theme's.

Visual check: `material` profile with `--animation-duration-appearance: 3000`
(user token), grim every ~65 ms: frames move monotonically from the light
frame to the dark one and end identical to the settled frame; live content
(CPU %) updates under the fade. Cheaper option for later: paint the new frame
once and mix two retained frames instead of repainting every frame (backlog).

## 2026-11-08 — Graph loads stop re-hashing and re-parsing unchanged modules

`working tree after 090ecbc3` · area: installed-graph load, `.mesh` parsing

**Correction to the entry below.** Its "startup `mount_components` is 229–253
ms" was a harness artifact: the profile never loaded the graph, so the first
`sync_composition_service_state` in `mount_components` paid the one graph load
(`load_installed_module_graph_cached`). There is no 230 ms mount cost; the cost
is the graph load itself.

`perf` (release, `installed_graph_load_loop`, 30 loads, 999 Hz) put the load at
about 229 ms, dominated by SHA-256 (15–17%) and `memmove` (about 10%) from
`module_tree_digest` reading and hashing every module file twice per load
(`graph_revision` input and `with_content_revision`, 18 MB), plus 59
`parse_component` calls (523 KB) at about a quarter of the load, repeated for the
same unchanged sources on every reload. Two memos:

- `module_tree_digest_excluding` keys a result on each file's relative path,
  length, mtime in nanoseconds and executable bit, and trusts an entry only when
  its newest file is over 2 s old (the racy-timestamp rule), so a same-length
  edit inside one timestamp tick is re-read. Bounded to 512 trees.
- `parse_component` memoizes successful results on the full source text (hash,
  then equality), 256 entries / 8 MiB, sources over 1 MiB bypass it, failures are
  never retained.

Release, shipped `config/` and `modules/`, warm loads: 228.991 ms before; 185.099
–188.701 ms with the digest memo; 76.800–77.837 ms with both (three runs of 20
loads). `shell_thread_reload_stall_profile`, 7 samples: synchronous candidate
load 207.557–233.457 ms before, 75.783–88.878 ms after; unchanged-graph
reconcile 210.329–235.720 ms before, 79.237–96.707 ms after. The worker path's
shell-thread time is unchanged at 6.7–9.3 ms. These synchronous loads still run
for profile switches, module enables and provider selection, now about a third
as long. Cold first loads in a fresh process do not benefit; startup is unchanged
except where the graph is read twice. Before/after suites: module 348 passed with
the same 3 failures as the baseline, component 116, frontend-runtime 748, shell
434, no new failures.

## 2026-11-08 — Watcher-triggered graph reconcile reads the graph off the shell thread

`working tree after b4a1b8e6` · area: shell loop stalls, hot reload

Every filesystem change that reached `reconcile_installed_graph` read and parsed
the whole installed graph on the shell thread, even when nothing changed. With
a file-watcher channel the read now runs on a worker and returns as
`ShellMessage::GraphCandidateLoaded`; requests that arrive during the read
coalesce into one rerun, and a read that raced a commit (`graph_epoch`) is
redone. Diff and activation stay on the shell thread. Without the channel
(tests, headless) the read is synchronous.

Release, shipped `config/` and `modules/`, `shell_thread_reload_stall_profile`
(ignored), 7 samples each: candidate load 213.814–233.457 ms; unchanged-graph
reconcile 214.634–235.720 ms on the shell thread before, 5.941–7.930 ms after
(request + completion; clone, diff and profile comparison remain). Settings
apply 0.001–0.002 ms and theme reload 0.032–0.068 ms were already negligible;
startup `mount_components` is 229–253 ms and unchanged. Graph reads for
user-initiated profile switches and package operations are still synchronous.
Shell suite 434 passed, 0 failed, 15 ignored.

## 2026-11-08 — GPU scene targets allocate in 64 px size classes

`working tree after 1412dcf2` · area: GPU scene worker, dmabuf presentation

The scene worker allocated its retained target and every dmabuf slot at the
exact rendered size, so a drag-resize recreated all of them, and the
compositor imported a new `wl_buffer` for each, on every pixel step. When
`wp_viewporter` is bound, allocations now round up to 64 physical px; the
output carries both the buffer and the rendered extent and presentation crops
with the existing viewport source. A resize inside a class keeps the allocation
and redraws the full rendered area. Without viewporter, allocation stays exact.

Release, `scene_worker_resize_drag_workload` (ignored), 1800×1200 → 2000×1200 in
1 px steps, 200 steps through the scene worker with readback, three
interleaved pairs on the NVIDIA RTX 4060 render node (first pair discarded as
warm-up): exact 4.641–4.693 ms/step vs classes 3.809–3.929 ms/step (about 0.8
ms, 17%). Most of the remaining step is harness readback. Allocation alone,
`gpu_resize_allocation_workload`, retained target + 3 dmabuf slots per size
change: NVIDIA 1.230–1.369 ms, AMD Radeon 780M 3.228–5.625 ms; classes pay that
about once per 64 px instead of per px. Compositor-side import cost and a live
Hyprland drag are not measured.
`scene_worker_keeps_the_allocation_across_a_resize_within_a_class` covers
allocation reuse and redraw of the grown area. `panel_chrome_and_text_paint_alike_on_gpu`
fails identically on the baseline.

## 2026-11-07 — Scope scene invalidation to resource consumers

`working tree` · area: recorded GPU scenes

Resource job completion now invalidates the requesting consumers' scene caches;
font and atlas changes remain global, and unscoped painting retains a global
fallback. New recordings still wait for all outstanding resource jobs.

Release, CPU scene recording, 1,025 box nodes on a 512×512 surface, 20 simulated
completions for a different consumer: three paired runs of the same binary
measured 21.923–26.750 ms with forced global invalidation versus 3.482–4.102 ms
with consumer-scoped completion. Global invalidation recorded 20,500 nodes;
scoped completion recorded zero. The comparison simulates the prior invalidation
policy and does not measure actual asset loading or GPU presentation. The
structural assertion is `scoped_resource_completion_profile` (ignored release
profile); the unchanged-frame overhead versus the previous binary is unmeasured.
Consumer isolation, shared-input invalidation and pixel parity tests pass.
Two production icon tests fail identically against the baseline in this environment.

## 2026-11-07 — Share Settings theme recommendation lookups

`working tree` · area: Settings appearance projection

Build font and icon membership maps once per theme-grid projection instead of
once per theme. Release CPU, real Settings component, 20 theme-state updates,
100 themes and 240 fonts plus 240 icon themes: three alternating runs measured
55.532–55.573 ms/update before and 12.760–12.847 ms/update after (4.32–4.36×).
The workload includes service delivery and effect flushing, not paint or
compositor presentation. No checked timing gate exists for this workload.

## 2026-11-07 — Settings theme-switch local baseline

`working tree` · area: Settings appearance profiling

Release, CPU raster, one 920×900 Settings Appearance surface with 240 seeded
resource entries; `theme_switch_frame_cost_profile` performs ten same-theme
invalidations and first paints per run. Three consecutive runs measured mean
`theme_changed` 3.609–3.778 ms and mean first paint 30.239–32.640 ms. These
are local component timings, not request-to-compositor latency; no optimization
or end-to-end speedup is claimed. The end-to-end trace remains open.

## 2026-09-30 — scroll and animation frames: wave 2 timed, wave 3 compositor blur via `ext-background-effect-v1`

`working tree` · area: paint-only frames, presentation blur protocols, backdrop policy, styling spec

Follows the "waves 1 and 2" entry below, which left wave 2 untimed.

**Wave 2 timing.** Release, desktop in use. Baseline is a worktree of `HEAD`
plus the wave-1 working tree as snapshotted before wave 2 began (its diff
against the current tree touches only wave-2 files and hunks), with today's
gate harness copied in. Four alternating runs per side, same machine:

| | scroll p50 | scroll p90 |
| --- | --- | --- |
| wave 1 | 11.57–13.59 ms | 12.81–15.11 ms |
| waves 1+2 | 8.18–8.42 ms | 9.31–9.56 ms |

`settings_scroll_frame_gate` still reports 90 frames, 90 passes, and no restyle
after the first frame on both sides.

`navigation_frame_cost_profile` with `MESH_BENCH_BACKDROP=in-surface`, default
60 events with the stage profiler on (not comparable to the 300-event
uninstrumented rows of the previous entry). Both sides painted 60 audio and
35 pointer frames; per-event cost:

| | paint only | pointer move | audio poll | render hooks alone |
| --- | --- | --- | --- | --- |
| wave 1 | 1.32–1.44 ms | 2.05–2.13 ms | 9.12–9.31 ms | 0.99–1.05 ms |
| waves 1+2 | 0.80–0.81 ms | 1.76–1.85 ms | 8.71–9.26 ms | 1.05–1.11 ms |

The audio poll is a restyle/relayout frame and is unchanged within noise, as
expected: wave 2 targets paint-only frames.

**Wave 3: `ext-background-effect-v1`.** The presentation backend binds
`ext_background_effect_manager_v1` next to the KDE manager
(`wayland_surface/backend/blur.rs`). The ext protocol is preferred while its
`capabilities` event carries `blur`, else KDE blur, else none; the choice is
re-read on every staging, so a capability that arrives late or is withdrawn
moves each surface's region onto the other protocol (or clears it).
`supports_compositor_backdrop_blur` now reports that live choice instead of the
KDE global's version, and the shell requests a paint on every component when
the backdrop policy flips, since an idle surface would otherwise keep display
lists built for the old policy. The per-surface object is still created lazily
and a region is only resent when it changes.

On Hyprland this selects `CompositorRegion`: the in-surface blur path is no
longer taken at all for the navigation bar, and the compositor blurs the
desktop behind the `.nav-shell-blur` region on its GPU. Live check, release
`mesh-shell start` for 8 s with `WAYLAND_DEBUG=1` (Hyprland, same session as
the entry below): `capabilities(1)` arrives, the bar gets one
`get_background_effect` and one `set_blur_region` with 19 rounded-corner band
rectangles (2880 px wide), and no protocol error. The visible result on screen
was not inspected, and the bar-hover session profile the plan called for was
not repeated.

Namespace decision (item 13): the `:blur` suffix stays when a protocol is
bound. Changing it would recreate the surface on a capability change, and it is
a name that user rules match; 04 §10 now tells users to leave the Hyprland
`layerrule` out on compositors with a protocol. 04 §10 was rewritten for the
protocol order, the runtime capability, and the no-protocol in-surface
fallback (outline only; the full contract remains in the in-surface blur
backlog item). The plan `2026-09-30-compositor-backdrop-blur.md` is removed.

**Verified.** New `blur_prefers_background_effect_only_while_it_can_blur`;
`mesh-core-presentation` passes (113). Debug `cargo test -p mesh-core-shell
-p mesh-core-render -p mesh-core-elements -p mesh-core-presentation
--no-fail-fast`: 42 failures. Against the wave-2 set, `phase98_*` passed and
`phase26_real_surface_baseline_emits_canonical_proof_measurements` plus three
`scheduler_*` tests failed; the scheduler tests pass alone (3/3) and `phase26_*`
fails alone but is in the pre-change baseline failure set. Clippy reports
nothing on the new code; rustfmt is clean on it.

## 2026-09-30 — scroll and animation frames, waves 1 and 2: one paint per frame, paint-only scroll ticks, cheaper paint-only frames

`working tree` · area: frame scheduling, scroll invalidation, backdrop blur, profiling harness, style animation, display-list pre-clip, layout, eligibility, runtime annotation

Implements the "Scroll and animation frames" backlog items filed by the
entry below. Wave 1 is measured; wave 2 is verified for correctness only.

**Wave 1.**

1. **Gate `settings_scroll_frame_gate`** (`appearance_profile.rs`, ignored,
   release). Real `@mesh/settings` Appearance page at 920x900 with a 240-entry
   resource catalog. The pointer hovers the page and transitions settle; then
   60 `TwoFingerScroll { dy: -4 }` frames and 30 momentum frames, 16 ms apart.
   Each frame runs the way `render_components_inner` does: paint only when
   `wants_render()`, plus one corrective pass when `wants_immediate_rerender()`.
   It fails when any frame paints twice, or any frame after the gesture's first
   restyles (the first frame claims scroll ownership, a one-time interaction
   restyle).
2. **No second pass for animation re-arm.** `next_frame_only_dirty` marks dirt
   that a live transition, keyframe, smooth scroll, or momentum tick schedules
   for the next frame. `wants_immediate_rerender` ignores it, and requires
   pending dirt, so an animating surface no longer re-runs a full pass before
   every present. Measurement and configure dirt still take the corrective pass.
3. **Paint-only scroll ticks.** Momentum and smooth-scroll ticks invalidate
   `PAINT | METRICS` when an offset moved, and `PAINT` alone while momentum
   waits out its 34 ms start delay (previously `VISUAL_REPAINT`).
4. **Empty in-surface backdrops are not blurred.** The painter skips
   `ApplyBackdropFilterInSurface` for a node that `compute_backdrop_regions`
   gave no read region, i.e. nothing is painted beneath it in the surface. The
   shipped navigation bar has exactly one such node (the `.nav-shell` root) and
   was blurring transparent pixels every frame. Pixels are unchanged.
5. **Profiling overhead.** The `#[cfg(test)]` focused proof snapshot is built
   only in debug test builds by default (`focused_proof_enabled`), so release
   benchmarks stop paying for it; tests that assert on it enable it. Per-rule
   restyle attribution now needs `MESH_PROFILE_STYLE_RULES=1`.

Scroll gate, release, desktop in use, alternating runs of the pre-change tree
(same harness) and the change:

| | frames | passes | restyled after first | frame p50 | frame p90 |
| --- | ---: | ---: | ---: | --- | --- |
| before (4 runs) | 71–89 | 142–177 | 70–88 | 13.24–30.12 ms | 17.65–34.58 ms |
| after (4 runs) | 90 | 90 | 0 | 8.10–11.60 ms | 12.36–14.40 ms |

"Before" frames often exceeded the 16 ms interval, so fewer fit in the run. The
machine drifted (one "before" run measured 13.24 ms, three measured
29.6–30.1 ms); the pass and restyle counts are not timing-dependent.

Navigation bar, `navigation_frame_cost_profile` with the new
`MESH_BENCH_BACKDROP=in-surface` switch (Hyprland's policy; the harness default
is the compositor policy, which paints no blur), 300 events × 3 runs,
alternating. Very noisy — the audio poll ranged 4.6–9.5 ms on each side, so no
audio claim is made. Pointer loop:

| | frames painted | per event | per painted frame |
| --- | ---: | --- | --- |
| before | 99–135 | 1.18–1.96 ms | 2.9–4.4 ms |
| after | 160 | 0.52–0.98 ms | 0.98–1.63 ms |

The "before" side painted fewer pointer frames; not investigated.

**Wave 2** (not timed yet — the release gates were not re-run).

6. **Style-animation pass skipped on paint-only frames with nothing live**
   (`should_run_style_animation_pass(styles_unchanged)`). Styles are not
   re-resolved on a paint-only retained frame, so no transition can start.
7. **Linear display-list pre-clip.** `should_preclip_child_subtree_with_transform`
   stops as soon as the growing union of visual bounds reaches the clip (the
   union only grows, so the answer is unchanged), and visual bounds come
   straight from the widget node instead of a full `DisplayPaintNode` per
   descendant. `early_exit_preclip_matches_the_full_subtree_union` compares it
   with the old union walk.
8. **`validate_widget_tree` skipped on no-op layout frames.** The incremental
   layout's existing "nothing affects geometry" return now happens before the
   validation walk; every frame that lays out still validates first.
9. **Local eligibility reads its attributes in one pass.** `NodeEligibility::local`
   did seven string-keyed binary searches (`hidden` and `inert` twice); one scan
   of the sorted list with a length-first string `match`, stopping after
   `"inert"`, reads all five.
10. **Scroll-only runtime annotation.** A paint-only retained frame whose
    annotation inputs (focus, hover path, pressed node, slider/input/checked
    values, window state, promoted windows, shortcut cache generation) equal
    the previous paint-only frame's writes only clamped scroll offsets into the
    retained metrics. A frame that ran layout never stores inputs, because
    annotation measures overflow before layout. A paint-only frame *can* change
    interaction state (a text selection clears the pressed node), which is why
    this compares inputs rather than trusting the dirty flags.
    `consecutive_scroll_frames_annotate_only_scroll_offsets` checks pixel
    equality against a twin forced through the full walk.

Item 11 (fingerprint only restyled nodes) was not done: its main trigger was
the momentum restyle removed in wave 1, and the remaining full-restyle frames
relayout, so a style-only dirty set would be incomplete. Backlog item reworded.

**Verified.** Debug `cargo test -p mesh-core-shell -p mesh-core-render
-p mesh-core-elements --no-fail-fast`, wave 1 against the pre-change tree in a
separate worktree and target dir: identical failure sets apart from the new
wave-1 tests (which fail on the old tree, as intended) and 14 render icon tests
that fail only in the worktree checkout. With wave 2, the same suites against
the wave-1 failure set: no new failures except
`phase98_pixel_equivalence_backend_update`, which passes 3/3 alone (a known
order-dependent test); `phase26_*` and three `scheduler_*` tests passed this
run. Clippy adds no warnings on the new code; rustfmt is clean on it.

## 2026-09-30 — settings scroll: every frame paints twice, and momentum ticks restore the full restyle

`working tree` · area: frame scheduling, scroll invalidation, display-list build, paint · investigation only, nothing landed

A live session capture with the new `./tools/profile-shell session` (CPU stacks
joined to the shell's input log and built-in stage timings; report by
`./tools/profile-report`). The operator idled, clicked through the navigation
bar, then scrolled the Settings Appearance page with a touchpad. Fixes are
filed in the backlog under "Scroll and animation frames"; the A/B numbers below
come from temporary patches that were reverted, not from rejected designs.

**Live session.** `profiling` build (release + line debuginfo), Hyprland,
`perf record -e cpu-clock -F 499 --call-graph dwarf,16384`, with the stage
profiler on (its per-rule style attribution adds ~5% `clock_gettime`, so
restyle shares are slightly inflated). Capture `profiles/session/20260930-142634`.

| activity | time | shell CPU (of one core) | renders/s | mean / max settings render |
| --- | ---: | ---: | ---: | --- |
| settings scroll (818 two-finger events) | 18.6 s | 58% (per-second peaks 72%) | 32.3 | 24.8 ms / 77.1 ms |
| navigation-bar clicks and hover | 11.2 s | 39% | 69.4 | — |
| idle | 4.7 s | 5% | 1.3 | — |

Scroll stage shares of wall time: full restyle 28.9%, paint 13.5%, paint
traversal 11.7% (text blits 1.29 s of 2.16 s), layout 8.1%, display-list update
7.6%, render-object sync 4.5%. Top self time: `retained_snapshot_with_render`
9.6%, `memcmp` 8.9% (mostly `interaction_contract::boolean_attribute` via
`NodeEligibility::local`), `memmove` 5.7%, `clock_gettime` 5.2% (profiler).

**Finding 1 — two full passes per presented frame.** Settings logged 1,294
paints for 652 presents; the navigation bar 976 paints for 520 presents. In
`render_components_inner` a surface is painted again before present whenever
`wants_immediate_rerender()` is true, and that is true whenever `wants_render()`
is and the pending work is not surface-configuration only. A live transition,
keyframe animation, smooth scroll, or momentum entry keeps `wants_render()`
true, so every animated frame is restyled, laid out, and painted twice before
the compositor sees either. The per-frame stage order in the activity
log shows the pair directly: restyle → layout → display list → paint, twice,
then one `present_commit`.

**Finding 2 — momentum and smooth-scroll ticks invalidate `STYLE`.** Direct
two-finger input invalidates `PAINT | METRICS`, which takes the paint-only path
from the 2026-08-08 entry "skip full style restyle on paint-only scroll frames".
`advance_scroll_inertia` and `advance_scroll_animations` invalidate
`VISUAL_REPAINT` (`STYLE | PAINT | ACCESSIBILITY | METRICS`). A momentum entry
is created on every finger event and ticks during its 34 ms start delay, so
every scroll frame — fingers down or not — carries `STYLE` and takes the
full-restyle branch, plus layout, full retained fingerprinting, and full
`normalize_accessibility`. That silently undid the 2026-08-08 fix; its gate
(`paint_only_frame_speedup`) invalidates `PAINT` directly and never sees
momentum.

**Headless reproduction.** Temporary ignored test on the real `@mesh/settings`
Appearance page, 920x900, large resource catalog: 60 frames of
`TwoFingerScroll { dy: -8 }` then 30 momentum frames, 16 ms apart, mirroring the
render loop's one extra pass. `cargo test --profile profiling`, three runs each:

| variant | passes / 90 frames | frame p50 | frame p90 |
| --- | ---: | --- | --- |
| current | 160–164 | 15.96–20.36 ms | 22.27–27.40 ms |
| no second pass | 90 | 15.32–15.40 ms | 24.22–24.45 ms |
| momentum ticks → `PAINT \| METRICS`, both passes | 162–167 | 12.30–16.64 ms | 16.60–25.79 ms |
| both | 90 | 11.63–11.86 ms | 22.67–24.35 ms |

The desktop was in use, so ranges are wide; the dirty flags are not noisy: with
the tick change every scroll frame reports `PAINT | METRICS` instead of
`STYLE | PAINT | ACCESSIBILITY | METRICS`, and the full restyle disappears.

**What a paint-only scroll frame still costs** (perf on the "both" variant,
samples inside `paint`, excluding the test's own idle-frame rebuilds):
display-list update 23.9% (`build_paint_subtree_with_transform` 14.3%, of which
the pre-clip bounds walk `subtree_bounds_at_with_transform` is most), painting
21.7% (text blits 14.4%), style-animation pass 11.6%
(`apply_style_animations_to_node` 8.6% + `collect_visual_styles_into` 3.0%),
`#[cfg(test)]` focused proof snapshot 10.6% (build + drop; test builds only),
`validate_widget_tree` inside layout 5.4%, runtime annotation 4.2%,
`normalize_accessibility_dirty` 2.3%. No glyph-atlas misses (fractional scroll
offsets do not defeat the cache).

**Finding 3 — navigation-bar interaction is dominated by in-surface blur.**
During bar clicks and hover, `ThreeBoxApproxPass::blurSegment` is 18.7% self
time and blur 21.9% inclusive, all from `.nav-shell-blur`'s
`backdrop-filter`. On Hyprland (no `org_kde_kwin_blur`) the policy is
`InSurfaceFilter`, so every damaged animation frame re-blurs the clipped
backdrop.

**Harness observations.** Direct `paint()` calls in the in-crate benchmarks
bypass `render_components_inner`, so none of them can see Finding 1, and the
`#[cfg(test)]` focused proof snapshot adds ~10% to every in-crate paint-only
frame measurement.

## 2026-09-30 — navigation bar: stop re-creating failed runtimes, scope style diagnostics, one-pass accessibility attributes

`working tree` · area: frontend runtime lifecycle, runtime style diagnostics, accessibility normalization, harness

Found by sampling `navigation_frame_cost_profile` under `perf` (release,
`nix develop`) rather than from the backlog. Three changes land; one experiment
was reverted; the harness had two defects of its own.

**1. A runtime that cannot be created is no longer re-created every frame.**
The bar's start-slot components (workspace list, window title) require
`mesh.wm`. With no provider, `create_runtime_for_component` built a whole Luau
context — host API install, storage open, i18n translator — then failed with
`InterfaceUnavailable`, dropped it, and rendered a placeholder. Nothing was
cached, so the next frame did it again: 411 creations over ~400 frames for two
instances, plus a `tracing::warn!` per frame. A surface's interface catalog and
capability grants are fixed for its lifetime, so `InterfaceUnavailable` and
`CapabilityDenied` creation failures are now remembered per instance key
(`failed_runtime_creations`) and cleared wherever the runtime map is rebuilt
(reload, frontend catalog change). The diagnostic issue stays open. This
affects any real session without a provider for a required interface, e.g. a
compositor with no `mesh.wm` backend.

**2. Runtime style diagnostics re-resolve only nodes the retained diff marked.**
`record_runtime_style_diagnostics` re-resolved every node's full style with
diagnostics after each rebuild, only to keep animation diagnostics — which all
land in the single `runtime` issue row. Its gate included
`retained_tree_generation`, which advances on every changed rebuild, so it ran
on every audio poll. When the only input that moved is the retained generation,
by exactly one step, and that update was non-structural, it now resolves only
nodes flagged `STYLE | ATTRIBUTES | STATE`. Each node is resolved in isolation
in both walks, so the per-node result is unchanged. Anything else takes the
full pass as before.

**3. Accessibility normalization reads a node's attributes in one pass.**
`normalized_info` did about 40 binary-search lookups per node (`aria-*` and
alias names, each a string compare chain). It now fills named slots in one scan
of the sorted attribute list and applies the same precedence chains.
`normalization_keeps_alias_precedence_and_empty_values` pins alias order, the
any-true `disabled` rule, and "empty `aria-role` does not fall back to `role`".

**Harness correction.** `navigation_frame_cost_profile` painted after every
event, whether or not the component wanted a frame, and its pointer loop ran
along `y = 40` — the bottom edge of the settled 40 px bar — so it never hovered
anything. A forced paint of an unchanged surface takes the conservative
full-rebuild path, which a session never does (`Shell::render_components`
checks `wants_render()`). The harness now paints only when asked, moves the
pointer through the bar's middle, leaves and settles hover transitions by wall
clock before the following loops, and reports how many events painted.
`MESH_BENCH_ONLY=<loop>` restricts a run to one loop for `perf`. Consequences
for earlier entries: the "media poll (unread)" costs (2.3–2.6 ms on 2026-09-21)
and every "pointer move" figure measured that forced-repaint path. In a session
an unread poll paints **0** frames. The harness catalog still has no `mesh.wm`
provider, so the start slot is two error placeholders here (see backlog).

**Measured.** Release under `nix develop`, interleaved runs of isolated builds.

Per change, as measured at the time (the first two on the old harness):

| change | workload (events × runs) | before | after |
| --- | --- | --- | --- |
| 1 | unread poll, old harness (200 × 3) | 2.05–2.17 ms | 1.53–1.55 ms |
| 1 | pointer, old harness (200 × 3) | 2.12–2.21 ms | 1.54–1.60 ms |
| 1 | audio poll, old harness (200 × 3) | 4.74–4.88 ms | 4.17 ms |
| 2 | audio poll, old harness (200 × 3) | 4.00 ms | 3.07–3.10 ms |
| 3 | audio poll, corrected harness (300 × 3) | 3.22–3.25 ms | 2.92–2.94 ms |

End to end, corrected harness on both sides, 300 events × 3 runs:

| workload | before | after |
| --- | --- | --- |
| audio poll (read; 300/300 paint) | 4.74–4.90 ms | **3.06–3.17 ms (1.53x)** |
| pointer across the bar (160/300 paint) | 0.49–0.52 ms | 0.46–0.48 ms |
| paint only | 0.49–0.50 ms | 0.47–0.49 ms (overlapping) |
| unread poll | 0 paints | 0 paints |

This machine drifted about 3% between batches (the same change-3 binary
measured 2.92–2.94 ms, then 3.03–3.10 ms), so compare only within a batch.

**Rejected — cheaper hashing in `validate_widget_tree`.** It runs a full-tree
walk on every build (~4% of an audio frame) with SipHash sets and a `String`
allocation per keyed node. Borrowed keys plus a multiply-rotate hasher:
3.03–3.07 ms vs 3.03–3.10 ms audio poll, fully overlapping. Reverted.

**Remaining profile (audio poll, after).** Template re-evaluation on the narrow
path is ~40% — mostly the three instances that read `mesh.audio`. Full-tree
`normalize_accessibility` is ~20%: narrow script frames cannot use
`normalize_accessibility_dirty`, because memo-reused subtrees are stored before
finalization and carry no normalized data. Tracked in the backlog.

**Verified.** New tests:
`unavailable_interface_runtime_failure_is_not_retried_every_frame` (a
remembered message is rendered verbatim on the next frame, so no retry occurred),
`animation_token_diagnostic_follows_a_non_structural_class_change` (fails with
the scoped branch disabled), and the precedence test above. Debug `cargo test
-p mesh-core-shell -p mesh-core-elements --no-fail-fast`: 10 and 31 failures,
the same counts as the same tree with these changes removed. The three names
that differed each way (`scheduler_*`, `phase26_*`, `phase98_*`,
`debug_snapshot_exposes_installed_module_graph_contracts`) behave identically
on both sides when run alone; `phase26_*` fails on both. rustfmt is clean on
the new code, and clippy adds no warnings.

## 2026-09-30 — a full-restyle style-share cache hits 99% and saves nothing

`archive/style-share-cache` (local branch, not landed) · area: style resolution

This targeted the backlog item "a tree-rebuild frame restyles memo-reused
subtrees". A `StyleShareCache` on each surface reused a prior `ComputedStyle`
whenever a node's resolution inputs were identical: tag, module, classes, id,
inline style, state, the parent's inherited style, and container size. Theme,
props, and rule identity formed the cache epoch. It was correct, and a
node-for-node equality test against the unshared restyle passed.

**Measured.** Release under `nix develop`, `appearance_frame_cost_profile` (real
`@mesh/settings` Appearance surface, 920x900, 60 unrelated `mesh.audio` frames),
three interleaved runs each against an isolated build of `0aff0b08`:
**15.51–15.91ms before, 15.13–16.07ms after** per service frame, fully
overlapping. The cache answered 39,428 of 39,720 lookups (99.3%), so the misses
were not the problem. Hashing and comparing the key, then cloning a whole
`ComputedStyle` into the node, costs about as much as resolving the style.

**What this rules out.** Value-level memoization of computed styles cannot beat
resolution while a hit still clones the full style. A win here needs the
restyle walk to *skip* nodes (a "styles still valid" mark on memo-reused
subtrees), or a cheaply shareable `ComputedStyle` (`Arc`/copy-on-write). The
backlog item stays open with that note.

Note: this harness's attributed second pass takes the `*_cached_profiled`
restyle path, which bypasses any unattributed restyle variant. Read only the
`MESH_PERF` wall-clock line when evaluating restyle changes.

## 2026-09-21 — the narrow service path engages, and sparse frames stop paying whole-stream costs

`working tree` · area: service invalidation, damage selection, display-list batch metrics

Completes the render-pipeline items opened on 2026-08-08. Four changes, plus a
correction to the harness that produced that entry's headline number.

**1. Render hooks no longer escalate a narrow service update.** The 2026-08-08
entry below diagnosed the cause correctly — shipped components read services in
Luau and assign derived template variables from `render()`, so `narrow_nodes` is
empty — but the fix is not to index script reads. It is that
`call_render_hooks` unconditionally called `invalidate_script_state()`
(`TREE_REBUILD` plus `surface_pixels_invalid`) whenever a hook wrote state. When
the hook is running *because* a service update already raised `SCRIPT_NARROW`,
it now keeps the frame on the narrow path: the template is still evaluated in
full, and `narrow_script_dirty_roots` plus the retained diff decide between a
scoped and a full synchronization. Structural changes still fall back.

**2. A `backdrop-filter` grows damage by the kernel reach, not to the whole
region.** `expand_damage_for_blur_regions` unioned any intersecting damage with
the entire blurred region, so a surface-spanning backdrop collapsed every
partial repaint to the full surface. Blur output at a pixel is a function of the
backdrop within the kernel reach of it, so the expansion is now
`inflate(damage, reach) ∩ region`. Each backdrop applies once, against the
damage as it stood before that backdrop — re-inflating a rect the same pass grew
cascades one reach at a time and refills the region, which is the bound being
avoided. `filter: blur()` layers keep the whole-region rule: that layer is
rasterized as a unit. `BackdropRegion` now carries its reach alongside the rect.

**3. Sparse display-list frames patch retained batch metadata.** Batch metrics
are a property of the whole ordered primitive stream, so `collect_display_entries`
walked every node and every primitive slot on every frame — including sparse
frames — purely to rebuild that stream. A new `BatchIndex` holds it as a segment
tree over `(node, slot)` leaves in paint order, each summary carrying its leading
and trailing run so two ranges join in constant time. A sparse frame descends to
the dirty nodes by recorded path and repairs `O(log n)` summaries. It is valid
only under the conditions `can_patch_sparse_entries` already requires (no
insert/remove/reorder/transform/clip/opacity/geometry change); anything broader
reseeds it. The old ordered-stream side channel is gone from the update path and
`compute_batch_metrics` survives only as the differential test oracle.

**4. Display-list command storage is segments, replayed directly.**
`PaintSequence` retains child sequences by `Arc` instead of flattening command
arrays into each ancestor. Replay consumes segments; the flat slice is built
lazily and only for the diagnostic accessors, which no production caller now
uses. (The eager reconstruction recorded as rejected below is not what this is.)

**Measured — damage.** Release profile under `nix develop`, the settled
1920x40 navigation bar, 60 sampled frames, `navigation_frame_cost_profile`,
three runs each.

| | before | after |
| --- | --- | --- |
| surface repainted per `mesh.audio` poll | 100.0% | 1.7% |
| frames at full surface | 60/60 | 1/60 |
| rects per frame | 1.00 | 0.05 |
| audio frame (ms) | 5.07–7.58 | 5.21–5.82 |

The one remaining full-surface frame is the first payload, which is a genuine
first-paint rebuild. Most later frames produce *no* damage at all: percent
40→41 changes the aria-label and the tooltip string, but the button renders an
icon whose bucket has not changed, so nothing visible moves. Wall-clock ranges
overlap — this harness paints into a local `PixelBuffer` and models neither the
SHM copy nor the compositor's re-blur of a damaged blurred layer surface, which
is where full-surface damage is actually paid.

**Measured — batch metrics.** Release profile,
`sparse_batch_metrics_beat_the_ordered_walk`, 4 dirty nodes of 4921 primitives,
2000 iterations, three runs: ordered walk 636–662ms, retained index 7.5–7.9ms,
**81.9–85.2x**. The same test asserts both paths report identical
`batch_count` / `batched_primitives` / `barrier_count`, and
`patched_batch_index_matches_a_full_ordered_scan` re-checks that equality against
a full scan across a sequence of sparse frames.

**Correction — the 2026-08-08 measurement was read through three harness bugs.**
The entry below reports "240/240 frames full-surface" from
`navigation_profile.rs`. That harness:

1. published `{"volume": N}` to `mesh.audio`, but the bar's `render()` reads
   `audio.percent` and returns early unless `audio.available` is set — so every
   loop in it, including the one labelled "audio poll (read)", was measuring a
   poll the bar ignores;
2. read `component.last_present_damage_rects` rather than taking it. A frame
   with zero damage leaves that accumulator untouched, so the loop re-reported
   the *previous* loop's full-surface rect and scored a frame that repainted
   nothing as 100%;
3. consequently reported "audio poll (read)" and "media poll (unread)" as
   near-identical costs, which is what an unread poll measured twice looks like.

The harness is fixed here. The conclusion survives: re-measured against clean
`main` with the corrected harness, the baseline really is 100.0% and 60/60
full-surface. The *magnitude* of the per-frame wall-clock claims in that entry
should not be reused — a genuine read now costs 5.0–6.0ms against 2.3–2.6ms for
an unread poll, where the old harness reported both as the same work.

**Correction — backdrop blur was not the latent amplifier it was recorded as.**
That entry lists `.nav-shell`'s `backdrop-filter` as a latent damage amplifier
waiting behind the narrow-path fix. With the narrow path engaged, the
navigation bar reports **zero** backdrop and filter-layer regions on these
frames, so it was not the next ceiling. Change 2 above is still correct and
still bounds the collapse — it is simply not what was holding this surface back.

**Not done — `FrameSnapshot::capture_dirty`.** The incremental semantic capture
is implemented and now proven: `dirty_capture_matches_a_full_capture` runs 33
label/layout/state mutations across 11 generated trees and asserts the
structurally shared result is indistinguishable from a full capture, node for
node, including the semantic diff; a second test asserts structural edits take
the fallback. It has no production caller, because its contract requires an
authoritative changed-node set "including layout propagation and interaction
state", and the only authoritative source — the retained tree diff — is computed
*after* `finalize_tree` captures the frame. Feeding it a non-exhaustive set
would silently publish stale accessibility data. Wiring it needs the frame
reordered so the retained diff precedes semantic capture, which is the
changed-node-fingerprint unification still open in the backlog.

**Verified.** Workspace tests under `nix develop`, `--no-fail-fast`, before and
after: 53 failures both, all pre-existing. The three membership differences
across runs are order-dependent or timing-dependent tests that reproduce on
clean `main` standalone
(`thread_vm_reclaims_dropped_context_environments`,
`skia_effect_linear_gradient_reuses_shader_for_moving_same_size_rects`,
`phase26_real_surface_baseline_emits_canonical_proof_measurements`, the last
depending on a process-global icon cache warmed by earlier tests). `cargo fmt`
clean; the two new files add no clippy warnings.

**Fixed along the way.** `annotate_runtime_tree_inner` removed `_mesh_focused`
from every unfocused node unconditionally. `attributes` lives inside the shared
authored payload, so a remove of an absent key still forced a copy-on-write
clone — breaking memo payload sharing for the whole subtree, and costing
allocation on exactly the frames the rest of this work makes cheap. Both
branches now check before writing.

---

## 2026-08-26 — enable Hyprland socket events in the active graph

`working tree` · area: Hyprland workspace reaction latency

The Hyprland backend already consumes `.socket2.sock` events, but the active
development graph approved only its `hyprctl` and socket-discovery commands.
Because `socat` and `nc` are optional capabilities and optional grants default
to denied, the backend could not start either stream and fell back to its
500 ms safety poll. The graph now explicitly approves both stream forms; the
backend will use whichever installed tool is available and retain polling only
when neither is available.

**Measured.** No live compositor before/after range is claimed in this
environment. The structural baseline is the configured 500 ms fallback; with
an approved stream, delivery is event-driven rather than gated by that poll.

## 2026-08-26 — skip unobserved theme-token fan-out and locale catalog recompilation

`working tree` · area: theme/locale switching

Theme revision publication now computes the changed-token identities once and
consults the existing service-delivery subscription index before constructing
individual `TokenChanged` payloads. Exact subscribers retain per-token events;
components without an authoritative observation summary remain conservative
fallback observers. Every revision still publishes the aggregate
`ThemeChanged.changed_tokens` payload.

Locale-only settings writes and settings-file reloads now replace the locale
selection while retaining the active immutable catalog `Arc`. Graph/profile
activation remains the owner of catalog snapshot preparation, so a source-set
change still reads, compiles, validates, and atomically replaces the snapshot.

**Measured.** Release profile under `nix develop`, three runs of
`unsubscribed_theme_token_event_gate_beats_fanout`: 100 batches of 215 token
changes, matching the shipped theme token count, with an indexed component
subscribed to `ThemeChanged` but not `TokenChanged`. Forced construction,
contract validation, and no-subscriber routing took 16.239–17.446ms; the exact
subscriber gate took 4.749–4.750us. This measures only the removed event work,
not an end-to-end theme-switch speedup. The ignored release gate requires the
subscriber path to finish before the forced-fan-out control.

**Verified.** The service-delivery slice passed 7 active tests; the focused
theme/locale regressions passed, including fallback-observer preservation,
individual-event delivery to a real subscriber, aggregate-only delivery without
one, durable locale revision commit, and catalog-snapshot pointer reuse. The
serialized theme slice passed 18 active tests and reproduced only the existing
`malformed_theme_reload_retains_last_known_good_snapshot` diagnostic-count
failure recorded in the current monthly log. Formatting and diff checks passed.
Workspace clippy remains blocked by the existing warning backlog, including
warnings in dependencies and 172 shell warnings with `--no-deps`.

---

## 2026-08-16 — key animation transition state by NodeId

`working tree` · area: animation identity and per-frame allocation

Transition state, previous visual snapshots, and the live transition set now
use the stable runtime `NodeId` assigned during tree annotation. The animation
walk no longer owns a mesh-key `String` and clones it into a live set for every
node on every frame. Keyframe registry entries remain string-based because
their names are authored CSS identities.

**Measured.** Release profile under `nix develop`, three runs of
`animation_node_id_keys_beats_string_keys`: 1,024 nodes and 5,000 passes over
the previous-style lookup plus live-set update. The former owned-string shape
took 296.090–805.982ms; the `NodeId` shape took 88.414–252.904ms, with paired
speedups of 3.19–3.47x. The checked ignored gate is
`animation_node_id_keys_beats_string_keys`.

**Verified.** `mesh-core-animation` passed 19 tests; the focused shell
animation slice passed 30 active tests with 4 ignored; formatting and diff
checks passed.

---

## 2026-08-15 — scope animation restyles and slider handler invalidation

area: retained style invalidation, slider input

Animation-only frames now enter the targeted restyle decision using the
existing `animation_only_frame` marker. When no interaction state changed, the
restyle walk is skipped while animated values are still applied and the
retained tree receives the animated dirty roots. Slider `change` and `release`
handlers likewise no longer force `TREE_REBUILD`; handler dispatch selects
`SCRIPT_NARROW` when reactive state changed, and the slider retains an
interaction repaint for handler-side effects that do not change script state.

**Measured.** Release profile under `nix develop`, three runs of the existing
`animation_scoped_retained_end_to_end_benchmark`: a 1,026-node tree with one
animated node over 250 frames. Forced full retained fingerprinting took
659.275–697.273ms; the scoped path took 351.863–398.864ms (1.748–1.874x).
The checked ignored gate is `animation_scoped_retained_end_to_end_benchmark`.

The new `slider_drag_handler_narrow_script_beats_full_rebuild` gate uses a
96-row surface and 200 drag frames per run. The former forced full rebuild took
373.980–939.031ms across three release runs; narrow script invalidation took
143.390–306.308ms (2.4–3.1x). The gate requires the narrow path to finish
before the forced rebuild control.

**Verified.** The focused animation and slider slices passed (30 and 18 active
tests respectively), including the new `waste:empty_restyle_avoided` proof and
the renamed narrow-invalidation regression. The full `mesh-core-shell --lib`
suite passed 667 tests with 6 already-recorded fixture/manifest/debug failures
and 128 ignored. `cargo fmt --all -- --check` passed.

---

## 2026-08-15 — pace service control writes and remove successful read-backs

area: runtime command dispatch, audio/brightness backends, service-backed input

Coalescable service setters now use a 100ms backend-command budget instead of
the former 16ms render-tick interval. The shell keeps leading-edge delivery
and last-wins trailing flushes, so optimistic state bindings keep controls
responsive without permitting external-process-backed setters to run at the
frame rate. Navigation brightness scroll now sends the absolute `set` value,
which makes it coalescable instead of issuing relative commands that cannot be
safely collapsed.

PipeWire and PulseAudio successful writes no longer synchronously reread state
when their monitor stream is active. The shell's optimistic binding is
confirmed by the stream or safety poll; failed writes and fallback polling
still reread state. The brightness provider likewise publishes a successful
requested level optimistically and leaves rounding/clamping correction to its
2-second safety poll.

**Baseline.** The live `profiling` capture from 2026-08-08 used a 16ms
interval, observed up to 62.5 volume commands/second, two `wpctl` launches per
command, 15.5ms CPU per launch, and 93.4% of one core in children versus 3.55%
for the shell process. That workload was on a live Hyprland session; the
current verification environment did not provide a compositor session, so no
live before/after CPU range is claimed here.

**Checked structural gate.** `coalescable_service_commands_use_a_backend_cost_budget`
proves leading-edge delivery, last-wins pending payloads, and trailing flush
after the 100ms budget. The bundled PipeWire and PulseAudio backend tests each
prove one successful setter produces only the write process when streaming;
the bundled brightness test proves a successful write publishes the requested
level without a read-back. The shipped navigation brightness tests cover wheel,
trackpad, configured sensitivity, and invalid-sensitivity fallback through the
coalescable absolute setter.

---

## 2026-08-08 — Hyprland stream events stop spawning full-state queries

area: backend host API, Hyprland provider, service events

The Hyprland backend now consumes authoritative `activewindow`, `workspace`,
and `workspacev2` socket payloads directly. Address-only or named-workspace
events query only their missing field, and structural workspace events query
only the workspace catalog. The 2-second full-state poll remains as a safety
net. State commits compare fields independently, so title-only changes emit
`WindowChanged` without the former redundant `WorkspaceChanged` event.

**Measured.** `profiling` build (optimized plus debuginfo, rustc/cargo 1.94.0),
live Hyprland session, active terminal title changing at approximately 10 Hz.
`perf record -F 997 -g` attached to the shell with child inheritance. Before,
a 30-second capture recorded 19,970 samples, or **66.8% of one core**; roughly
76% of samples were `hyprctl`, mostly dynamic-linker startup. The first fixed
20-second control recorded 3,708 samples, or 18.6% of one core, with `hyprctl`
down to roughly 16% of samples and primarily the intended safety poll. After
demoting title-only state logs from info to debug, a final 20-second Settings
scroll recorded 3,163 samples, or **15.9% of one core** including children: a
**4.20x** reduction from the original scroll capture. The event path itself
moved from three `hyprctl` launches per title change (about 30
launches/second in this workload) to zero.

The paired shell-only controls also showed why the symptom looked like scroll
cost: ordinary scrolling used 9.2% of one core while the no-scroll title-storm
control used 10.1%. Scrolling added no measurable shell CPU in that capture.

**Checked structural gate.** The
`hyprland_stream_events_query_only_missing_fields_and_emit_selectively`
regression requires zero subprocesses plus only `WindowChanged` for an
`activewindow` payload, zero subprocesses plus only `WorkspaceChanged` for a
`workspacev2` payload, and exactly one workspace-catalog query for an
`openwindow` event. The full `mesh-core-scripting` suite passed: 178 active,
27 ignored.

---

## 2026-08-08 — geometry-only retained snapshots skip style and attribute hashing

area: retained tree diff, scroll frames

Scoped retained updates now distinguish authoritative dirty roots from clean
nodes whose geometry changed through layout propagation. Dirty roots still
compute the complete layout, style, attribute, child, state, and render diff.
For geometry-only nodes, `retained_snapshot_with_render` refreshes the layout
fingerprint and reuses the retained style and attribute hashes, child ids, and
state. This removes the ~70-field `ComputedStyle` hash and full attribute-map
hash from each moved row without weakening full-diff detection at dirty roots.

**Measured.** `release` profile under `nix develop` (rustc/cargo 1.94.0), local
development host, three runs of 2,000 geometry-only frames with 256 moved rows.
Each row carries four children and representative class, resource-id, and
accessibility attributes. The control recomputes the former full retained
snapshot; the split path recomputes layout only. Full fingerprinting took
192.294–193.961ms; split fingerprinting took 62.866–62.967ms, a **3.06–3.08x**
speedup. The checked `geometry_only_fingerprint_speedup` gate requires 2.5x.

**Verified.** The retained-tree suite passed 25 active tests. Focused parity
tests passed for propagated layout plus simultaneous dirty-root style,
attribute, and state changes, and for the end-to-end paint-only scroll against
the forced-full control. `cargo check -p mesh-core-shell` passed in the Nix dev
shell; the direct host check remains blocked by the already-recorded stale Nix
`ld-wrapper.sh` path.

---

## 2026-08-08 — live scroll profile: retained fingerprinting is the hot path

area: retained tree diff, scroll frames

Corrects the entry below that attributed a live scroll's cost to subprocess
spawning. A verified 120-second capture of a real scroll on the **release**
build puts the cost in the shell's own render path.

**Measured.** `release` build, live Hyprland session, `perf record -F 997 -g`
on the shell and its children for 120s while a person scrolled, plus
`/proc/<pid>/stat` accounting:

| | |
| --- | --- |
| shell process | 38.50% of one core |
| its children | 12.90% of one core |
| samples: `mesh-shell` | **89.49%** |
| samples: `wpctl` | 7.35% |
| samples: `hyprctl` | 2.78% |

**The shell's own top self-time:**

```
13.68%  runtime_tree::fingerprint::retained_snapshot_with_render
 5.73%  __memmove_avx512_unaligned_erms
 5.13%  __memcmp_evex_movbe
 4.35%  mesh_core_elements::attributes::AttributeMap::get
 6.21%  malloc / free / cfree / malloc_consolidate (combined)
 1.52%  display_list::paint_node::build_paint_node_with_previous
 2.51%  core::hash::sip::Hasher::write (two entries)
 1.43%  animation::apply_style_animations_to_node
 2.65%  skia srcover_rgba_8888 + rect_memset32
 1.03%  taffy::compute::flexbox::compute_preliminary
```

`retained_snapshot_with_render` is the single hottest function in the process by
a factor of two. It rebuilds, per visited node per frame, a `LayoutFingerprint`,
a `style_fingerprint` over ~70 `ComputedStyle` fields, an `attributes_fingerprint`
over the whole attribute map, and a `child_ids` Vec. Scrolling a list moves
every visible row, so every row's layout fingerprint legitimately changes — but
its style and attributes did not, and both are re-hashed anyway. The
`memmove`/`memcmp`/`AttributeMap::get`/SipHash mass behind it is the same walk.

Actual rasterization is ~2.7% (`srcover_rgba_8888`, `rect_memset32`).

**Correction.** The 2026-08-08 entry titled "scroll-to-100%-CPU is subprocess
spawning" measured a scroll that put children at 93.4% and the shell at 3.55%.
That capture is not wrong, but it was not representative: it evidently caught a
scroll over the volume button, where `onVolumeScroll` → `audio.set_volume()`
drives two `wpctl` launches per command. This capture, over an ordinary scroll,
spawned 695 `wpctl` and 174 `hyprctl` processes in 120s (5.8/s and 1.5/s) for
only 7.35% and 2.78% of samples. Both costs are real; which dominates depends
on what the pointer is over. The spawn storm is the narrower case, and the
retained-diff cost is the general one.

**Magnitude, confirmed by the operator.** The shell averaged 38.5% of a core
across the whole 120s window because the scrolling was intermittent; `btop` on
the same pid showed `mesh-shell` peaking near **80% of one core** during active
scrolling, and nothing reaching 100%. The peak sits on the shell process, not
on its children, which is what the 89.49%-of-samples split already indicated.

---

## 2026-08-08 — the reported slowness was a debug build

area: developer workflow, dev-shell guidance

Every measurement in this log's 2026-08-08 entries was taken against the
`profiling` build (`inherits = "release"`). The shell actually running on the
development host was `target/debug/mesh-shell` — unoptimized.

**Measured.** Same host, same shipped graph, idle with no interaction,
20-second windows, `/proc/<pid>/stat`:

| build | shell process | its children |
| --- | --- | --- |
| `profiling` (optimized) | 0.20–0.27% of one core | 6.6% |
| `debug` | **5.55%** of one core | 14.7% |

**~21–28x** on the render loop at idle. Applied to the 3.55% the optimized
shell used during a live scroll, the debug build lands at roughly a full core —
which is what the reported `btop` reading showed, on the `mesh-shell` process
itself rather than on its children.

**Why it happened.** The `nix develop` banner prints
`Run: cargo run -p mesh-tools-cli --bin mesh-shell -- start`, which builds and
runs the debug profile. That line is the first thing shown on entering the dev
shell, so it is the default path into running the shell, and nothing downstream
distinguishes the resulting binary from a release one at runtime.

**This does not retract the other findings.** The subprocess-spawn storm
recorded below was measured on the *optimized* build and is build-independent:
`wpctl` costs 15.5ms of CPU per launch regardless of how MESH was compiled, and
a scroll over the volume button still drove children to 93.4% of a core there.
A debug build and a spawn storm are two separate problems that happened to
produce the same symptom. Fixing the build does not fix the spawn rate.

---

## 2026-08-08 — scroll-to-100%-CPU is subprocess spawning, not rendering

area: backend host API, command throttle, service method dispatch

A reported "scrolling pegs a core" reproduced against the live shell. The
renderer is not involved.

**Measured.** `profiling` build, live Hyprland session, 60-second
`perf record -F 997 -g --no-inherit` on the shell plus `/proc/<pid>/stat`
accounting, while a person scrolled continuously:

| | % of one core |
| --- | --- |
| shell process (all its threads, render loop included) | **3.55** |
| its reaped children | **93.40** |

The shell's own samples are dominated by Luau on the tokio workers —
`luau_execute` 10.2%, `luaS_newlstr` 3.5%, `luaM_newgco_` 2.0%,
`mlua::state::LuaGuard::new` 1.5%, `mesh_core_scripting::backend::exec_stream::spawn_stream`
1.1% — i.e. backend command dispatch, not painting. No render stage appears
above 1%.

**Mechanism.** `volume-button.mesh` binds `onscroll` / `ontwofingerscroll` to
`onVolumeScroll`, which calls `audio.set_volume()`. Commands are throttled to
`COMMAND_THROTTLE_INTERVAL` = 16ms, so a continuous scroll dispatches up to
62.5 commands per second. Each one costs **two** subprocess spawns:
`on_command_set_volume` runs `wpctl set-volume`, then `refresh_state()` →
`read_state()` → `wpctl get-volume`.

A `wpctl` invocation costs **15.5ms of CPU** on this host (0.31s for 20 runs,
0.16 user + 0.15 sys), almost all of it dynamic-linker work — the earlier
system profile put `do_lookup_x`, `strcmp`, `_dl_lookup_symbol_x` and
`_dl_relocate_object_no_relro` at the top for exactly these children. The
source comment at `read_state` estimates ~20ms per invocation, so the cost was
known; what was missing is that the throttle permits it 125 times a second.

```
 10 commands/s ->  20 spawns/s ->  31% of one core
 20 commands/s ->  40 spawns/s ->  62% of one core
 30 commands/s ->  60 spawns/s ->  93% of one core   <- matches the capture
 62 commands/s -> 125 spawns/s -> 194% of one core   <- what the throttle allows
```

The 16ms throttle is tuned for a *render* budget; it is roughly 30x too
permissive for an operation whose implementation is a process launch.

**Scope.** The same shape applies wherever a scroll or drag maps to a service
method backed by `mesh.exec`: brightness scroll (`brightnessctl`), and audio
slider drags in the popover. The `refresh_state()` round-trip after every write
doubles it, and is redundant while `pw-mon` is already streaming state.

**Context: this is not the idle cost.** At rest, and with Settings merely open
and untouched, children stay at 6.6% and the shell process at 0.2–0.3%.
Scrolling is what moves it, and only when the pointer is over a control whose
handler writes to a service.

---

## 2026-08-08 — live shell capture: the render loop is idle-cheap, backend polling is not

area: measurement only — running shell on a real Hyprland session

The frame profiles below measure `component.paint()` in isolation. This entry
measures the actual shipped shell running against the user's live compositor,
to test whether per-frame cost explains a perceived frame-rate problem. It does
not.

**Setup.** `profiling` build of `mesh-shell start`, shipped root graph
(`@mesh/navigation-bar` as layout entrypoint, pipewire-audio and
backlight-brightness providers), Hyprland session, 1920px output. CPU measured
from `/proc/<pid>/stat` — fields 14/15 for the process, 16/17 for reaped
children — over 20-second windows with no interaction.

| | % of one core |
| --- | --- |
| shell process itself (render loop, at rest) | **0.20** |
| its reaped children (`hyprctl`, `wpctl`, `brightnessctl`) | **6.40** |
| Hyprland, with the MESH bar running | 2.10 |
| Hyprland, with MESH stopped | 3.05 |

**The render loop is not the cost.** At rest the shell burns a fifth of a
percent of a core. A service poll only rebuilds when the payload actually
changed, so an unchanging volume/network/brightness reading costs nothing —
the full-surface rebuild recorded in the entry below fires on real changes, not
on every poll.

**Backend polling costs 32x the rest of the shell.** `perf record -F 997 -g` on
the shell and its children put ~45% of all samples in `hyprctl`, and most of
that in the dynamic linker (`do_lookup_x`, `strcmp`, `_dl_lookup_symbol_x`,
`_dl_relocate_object_no_relro`) — process startup, not work. A 15-second window
contained 24 distinct `hyprctl` processes, 15 `wpctl`, and 7 `brightnessctl`,
matching the shipped poll intervals (hyprland-wm 500ms, audio 1000ms,
brightness 2000ms) at roughly three `fork`+`exec` per second, forever. The
already-open backlog item for push-based backend primitives now has its
measurement: 6.4% of a core, continuously, for no state change.

Not every backend does this: `pw-mon` and `socat` appear as *persistent*
children across every sample, so the event-stream adoption path already works
where it is used.

**MESH costs the compositor nothing at rest.** Hyprland's own CPU was
unchanged — marginally lower — with the bar running. The concern that
full-surface damage on a `layerrule = blur` surface forces continuous
compositor re-blur is not observable at rest, because at rest the bar does not
damage. It remains untested under animation.

**A transient, not a leak.** An early window showed the shell process at
98–99% of a core for roughly a minute after startup, which did not reproduce in
any later window on the same or a fresh process; steady state is consistently
0.1–0.4%. Startup work (module compilation, icon rasterization, backend spawn)
is the likely explanation. Recorded because it was observed, not as a finding —
it was not isolated.

**Still unmeasured.** Interactive frame timing. Driving the shell over IPC
(`shell:debug_benchmark:<scenario>`) exercises the scenarios but their results
surface only in the debug inspector, and pointer interaction cannot be
synthesized from here. Whether a specific surface drops frames under a specific
interaction needs a capture taken while a person interacts with it.

---

## 2026-08-08 — every service poll repaints the whole navigation bar

area: measurement only — service invalidation, damage selection

Follow-up to the frame profile below, chasing a perceived frame-rate problem
that the per-frame CPU numbers do not explain: 0.4–2.6ms of work per surface is
several hundred frames per second of headroom, so something forces work rather
than costing it.

**Measured.** `profiling` profile under `nix develop` (rustc/cargo 1.94.0), the
settled 1920x56 navigation bar, 240 sampled frames per run. A `mesh.audio`
volume change — the most ordinary update the bar receives — produces:

```
dirty = SCRIPT|STATE|STYLE|LAYOUT|PAINT|TEXT|ACCESSIBILITY|METRICS  (TREE_REBUILD)
damage = 1 rect, 1920x56 = 100.0% of the surface, 240/240 frames full-surface
```

Every poll is a full Luau tree rebuild, a full style walk, a full-surface
repaint, a full SHM copy, and full compositor damage. The narrow path exists
(`SCRIPT_NARROW`, `invalidate_service_template_nodes`) and never engages.

**Why.** `handle_service_event` takes the narrow path only when
`node_service_field_deps.nodes_reading_field(service, field)` is non-empty, and
that index is populated from `WidgetNode::service_field_reads` — i.e. only when
a **template** interpolates the service field directly. Every shipped navigation
component instead does the idiomatic thing: `local audio = require("mesh.audio")`
in Luau, deriving `icon_name` / `audio_tooltip_value` for the template to bind.
Those nodes record no service field read, `narrow_nodes` is empty, and the code
falls back to `invalidate_script_state()` → `TREE_REBUILD` →
`requires_tree_rebuild` → full-surface damage. The narrow service path is
effectively dead for the module-authoring pattern the project recommends.

**Poll rates** in the shipped graph: audio 1000ms (250ms while a stream is
active), network 1000ms, hyprland-wm 500ms, brightness 2000ms, power 10s, media
5s, theme 5s — roughly 4 full-surface bar repaints per second at rest, ~7 during
audio activity.

**Ruled out by measurement.**

- *Slots.* The customizable `<slot>` elements added in 56016c9e were the first
  suspect via `template_has_dynamic_structure`. Restoring the pre-slot HEAD~1
  template gave the identical result (`narrow_supported=false`, 100% damage,
  2.451–2.468ms audio frames vs 2.575–2.586ms), so slots are not the cause.
- *Backdrop blur.* `.nav-shell` carries `backdrop-filter: blur()` at the bar
  root, and `expand_damage_for_blur_regions` unions any intersecting damage with
  the whole blurred region — so it *would* collapse partial damage to the full
  surface. But damage is already 100% without it: flipping the `blur_enabled`
  prop default to false changed neither the damage (100.0%, 240/240) nor the
  frame cost (2.383–2.419ms vs 2.575–2.586ms). It is a latent amplifier, not the
  current cause.

**Not measured here.** These numbers are `component.paint()` into a
`PixelBuffer` only. The SHM copy, the Wayland commit, serial paint of every
surface in one loop iteration, and the compositor's own cost for a damaged
blurred layer surface are all outside them. On Hyprland the bar opts into
`layerrule = blur` via its `:blur` namespace, so each full-surface damage also
forces a compositor re-blur of the whole bar. Quantifying that needs a live
`./tools/profile-shell` capture against a running shell.

---

## 2026-08-08 — navigation-bar frame profile and paint-path hotspot survey

area: measurement only — frame cost attribution across the shipped surfaces

No behavior changed. This entry records a baseline for the always-on surface,
which had none, plus a sampling profile of where a steady-state frame actually
goes.

**New gate.** `navigation_frame_cost_profile` (release-only, ignored) drives the
real `@mesh/navigation-bar` module the way the session does: a poll of a service
it reads (`mesh.audio`), a poll of one it does not (`mesh.media`), a pointer
crossing the bar, and a plain repaint. `MESH_BENCH_FRAMES` scales the loops for
sampling. The existing `appearance_frame_cost_profile` gained per-rule and
per-command attribution output.

**Settle first.** A surface painted at an extent its content does not measure to
re-raises `STYLE|LAYOUT|PAINT|METRICS` and never reaches a fast path. The bar
measures 1920x56; the harness adopts that before measuring, and prints the
measured size and the resulting dirty flags so an unsettled run is visible
rather than silently reported as steady state.

**Measured.** `profiling` profile (release + debuginfo, rustc/cargo 1.94.0)
under `nix develop`, local development host, three runs of 4,000 frames per
loop against the 107-node settled bar at 1920x56:

| frame kind | ms/frame |
| --- | --- |
| `mesh.audio` poll (the bar reads it) | 2.575–2.586 |
| `mesh.media` poll (nothing reads it) | 1.601–1.606 |
| pointer move | 1.357–1.373 |
| paint only | 0.413–0.421 |
| render hooks alone | 0.309–0.314 |

Instrumented stage split of the audio-poll frame (60 frames; attribution
inflates absolute values, so read the shares): style_restyle 1.93ms, tree_build
1.22ms, paint 0.46ms (paint_traversal 0.43ms), render_object_sync 0.12ms,
layout 0.07ms, retained_display_list_update 0.010ms, text_shaping 0.000ms.

**Where the cycles go.** `perf record -F 997`, 26K samples, instrumented passes
excluded so per-rule attribution does not appear as a production cost. Self
time: the glibc allocator totals ~27% (`_int_malloc` 8.9, `_int_free_chunk`
4.9, `cfree` 3.4, `malloc_consolidate` 3.0, `__libc_malloc2` 3.0, `malloc` 2.1,
`unlink_chunk` 1.3), plus `memmove` 4.3% and `memcmp` 3.7% from string traffic.
Named work: `HashMap::clone` 4.6% inclusive, `format!` 4.0% inclusive,
`collect_focused_nodes` 2.1% inclusive, `style_fingerprint` 2.0%,
`attributes_fingerprint` 2.0%, taffy flexbox 3.1%, Luau GC 2.5%, SipHash 2.1%,
`AttributeMap::get` 1.6%, `ComputedStyle::clone` 1.3%. Skia's
`blit_row_color32` — the actual pixel fill — is 0.75%. **Rasterization is not
the bottleneck; per-frame allocation and string hashing in shell bookkeeping
is.**

**A/B: the per-paint focused proof snapshot.** `build_focused_proof_snapshot`
runs on every paint and is read only by tests. It allocates several `String`s
per node per frame (`node.id.to_string()` twice, `accesskit_node_id_for`'s
`format!`, cloned `role`/`aria-label`, and a
`"parley_text::{content}::…"` format per text node). Skipping it behind a
temporary env gate, three runs each on the 556-node Appearance surface:
paint-only 1.977–2.204ms → 1.603–1.698ms (**~19%**), resource-list scroll
2.613–2.715ms → 2.279–2.365ms (**~13%**), unrelated service frame
8.182–8.673ms → 7.898–8.258ms (~4%). On the 107-node bar the same gate is worth
~4–8%. The gate was reverted; nothing in the tree carries it.

**A live animation defeats targeted restyle.** While any transition or keyframe
animation is unfinished anywhere in a surface,
`invalidate_animation_style_path` raises `VISUAL_REPAINT`, which carries no
`STATE` bit — and `STATE` is exactly what selects the targeted
interaction-restyle branch. Every frame for the animation's duration therefore
restyles the whole tree rather than the animating nodes. Measured on the bar:
frames taken while a hover transition is live cost 0.87ms paint-only versus
0.413–0.421ms once nothing is animating, a **2.1x** difference on identical
content. `.bubble-option-core`'s `animation-iteration-count: infinite` was
tested as a cause and ruled out — making it finite changed nothing.

**Not reproduced as a problem.** Text shaping and icon rasterization are
0.000–0.006ms per frame; the glyph and raster caches are doing their job.
`retained_display_list_update` is 0.010ms. Neither needs work.

---

## 2026-08-08 — service fan-out stops invalidating components that cannot see it

area: service updates, component render memoization, render hooks

The Settings Appearance page stuttered under ordinary background service
traffic. Profiling a real `@mesh/settings` surface showed a frame triggered by
an unrelated `mesh.audio` poll costing 12.4ms against 2.1ms for a paint-only
frame, with component memoization hitting **zero** times: every one of the six
page instances was re-instantiated on every tick. Two independent causes:

1. **Read capability is declared per module**, so all seven runtimes of
   `@mesh/settings` received every payload the module may read. The
   `ScriptState` write marked each instance dirty and advanced the
   `mutation_generation` that the memo's subtree stamp is keyed on, so an audio
   poll invalidated Appearance, Wi-Fi, Bluetooth, Device and Advanced alike.
   A runtime that has completed a template evaluation now has authoritative
   read sets: if the update reaches it through neither the service proxy, the
   `<service>` state member, nor the `last_service_update` trace, the value is
   installed non-reactively (`set_unobserved_value_with_fingerprint`) — correct
   for a later first read, but not a mutation.
2. **Declaring `render()` disabled the selective service build outright.** The
   hooks now run in `paint` before the dirty flags are snapshotted, and the
   gate is what a hook actually wrote: a hook whose writes no template reads
   leaves the retained and selective paths available, using the same
   `dirty_state_affects_template` rule that event-handler dispatch already
   applies. Running hooks before the snapshot also folds their invalidation
   into the current frame instead of costing an extra one.

`changed_public_members` is now deduplicated on push: a frame that never
rebuilds no longer clears it, so blind pushes could grow it without bound.

**Measured.** Release under `nix develop` (rustc/cargo 1.94.0), three repeated
runs of the `appearance_frame_cost_profile` workload — a real `@mesh/settings`
surface at 920x900 showing Appearance over a 240-icon-theme plus
240-font-family catalog (556-node tree), 60 frames each of an unrelated
`mesh.audio` payload change plus paint. Before: 12.186–12.376ms per frame.
After: 8.181–8.593ms per frame, a **1.42–1.51x** improvement from the observed
ranges. Stage breakdown per frame moved from tree_build 6.9ms / restyle 2.9ms
to tree_build 3.4ms / restyle 2.8ms, and the render hooks themselves from
0.793–0.800ms to 0.584–0.633ms. Paint-only frames (2.06→1.94ms) and
resource-list scroll frames (2.65→2.65ms) were unchanged within noise. The
checked gate is behavioural, not timed:
`audio_polls_reuse_every_settings_page_appearance_does_not_read` pins five
memo reuses per audio poll and asserts Appearance content still paints.

**Not fixed.** The rebuild frame still restyles the memo-reused subtrees,
because memo entries are stored pre-restyle to stay position-independent.
That is 2.8ms of the remaining 8.6ms and is now a backlog item.

**Verified.** `mesh-core-shell --lib`: 659 passed, 6 failed, 126 ignored — the
six are the pre-existing shipped-navigation, inspector, backend-lifecycle and
debug-fixture failures present on `main` before this change (baseline: 656
passed, same 6 failed). `mesh-core-scripting` 177 passed, `mesh-core-elements`
213 passed, `mesh-core-frontend` 64 passed. `cargo fmt --all -- --check` and
`git diff --check` passed.

Two tests encoded the superseded rules and were replaced rather than deleted:
`service_template_with_render_hook_keeps_full_evaluation_fallback` split into
an inert-hook case (reuse expected) and a writing-hook case (fallback
expected), and `immediate_rerender_preserves_present_damage_from_first_pass`
now tolerates the second pass being unnecessary while still requiring present
damage and the hook-derived label in the same frame.

## 2026-08-08 — skip full style restyle on paint-only scroll frames

area: retained component rendering, Appearance scrolling

Paint-only invalidations now reuse the existing computed styles and retained
layout. Scroll ticks still update runtime scroll metrics and run the retained
display-list damage/paint path, while script, state, style, layout, and text
invalidations keep their existing restyle behavior. This removes a full style
resolver walk from every scroll frame in large settings trees.

**Measured.** Release under `nix develop` (rustc/cargo 1.94.0), three repeated
samples of the existing `paint_only_frame_speedup` workload: a 2,050-node
retained tree with 150 paint-only frames per sample, with optimized and legacy
versions measured in separate controlled batches. The legacy scoped path took
353.298–364.946ms; the paint-only style-reuse path took 236.227–245.235ms
(1.44–1.55x faster from the observed ranges). The gate passed all three
optimized samples. The Appearance regression also uses a 240-icon-theme plus
240-font-family catalog and verifies the bounded 48-row tree remains scrollable
and paints after a retained scroll update.

**Verified.** Focused Appearance integration test, bounded Appearance resource
list regression, release retained paint benchmark, `cargo fmt --all -- --check`,
and `git diff --check` passed.

## 2026-08-08 — sparse retained-layout dirty-node handoff

area: retained Taffy layout synchronization

Layout-dirty frames now receive owned copy-on-write snapshots for the nodes
whose layout, style, or text inputs changed. The retained layout engine applies
their Taffy styles and text contexts directly, avoiding a second clean-tree
walk to resolve IDs; structural and unkeyed reconciliation still use the full
safe path. The parity suite covers keyed updates and structural add/remove/
reorder fallbacks.

**Measured.** Release with the local linker fallback, three runs of 2,000
one-leaf width updates on a 1,365-node `4^0..5` retained tree: the ID-based
tree-walk path took 318.384–320.724ms, while owned dirty snapshots took
234.558–242.892ms (1.31–1.37x). The
`retained_layout_dirty_snapshots_beat_tree_walk` gate passed all three runs.
An earlier broad-subtree shape was slower because cloning a 341-node dirty
subtree outweighed the walk; the shipped path is intended for sparse dirty
sets, which is the retained-tree contract.

**Verified.** `cargo test -p mesh-core-elements retained_layout --lib` passed
(7 active tests), and the release gate passed.

## 2026-08-04 — bounded Appearance resource materialization

area: settings frontend, component tree size

The Appearance page now materializes installed icon themes and font families
in 24-row increments. Each list keeps the complete service catalog available
through a localized **Show more** control, while the initial Settings tree pays
style, layout, retained-diff, and paint costs only for the first visible-sized
batch. A regression publishes 240 icon themes and 240 font families and checks
that the initial tree contains exactly 48 resource option rows.

**Measured.** Release under `nix develop` (rustc/cargo 1.94.0), five samples of
24 Settings page switches across all six pages after publishing the 240+240
resource catalog. Eager materialization took 2.738–2.791s (median 2.764s) and
produced a 2,710-node tree; bounded materialization took 174.038–264.745ms
(median 177.284ms) and produced a 550-node tree. Median page-switch throughput
improved 15.59x and the retained tree was 4.93x smaller. The checked
`settings_appearance_resource_lists_are_bounded` gate pins the 24+24 initial
row bound.

**Verified.** The bounded-catalog regression and the shipped Settings
backend/Appearance integration test pass in release. The latter covers theme,
icon-theme, and font selection requests with the richer service catalog.

## 2026-08-02 — Frontend catalog compilation reuse

`working tree` · area: frontend catalog

Live frontend activation, deactivation, and profile switches now retain an
existing compiled frontend module when its normalized manifest and complete
watched `.mesh` source fingerprint match. The catalog continues to rebuild
slot-contribution and validation indexes against the new graph; narrowing those
indexes to graph deltas remains open in `docs/BACKLOG.md`.

**Not measured.** The checkout's configured Nix linker wrapper references a
missing store path, preventing `cargo check -p mesh-core-shell` from linking
dependencies. The change has a pointer-identity regression test; benchmark it
once the toolchain is repaired before making a speedup claim.

Archived record of the performance work tracked in `todo.md`, moved here on
2026-07-13 to keep the backlog readable. This file is **history, not backlog**:
the canonical open-item list lives in `todo.md`. Checkbox state, progress
narratives, measurements, and section letters (A–V) below are preserved
verbatim as of the archive date; open items listed here also have a current,
slimmed entry in `todo.md`.

Every entry keeps its benchmark numbers so future work can compare against the
recorded baselines. Sections M–V were focused per-subsystem deep dives; see
`PERFORMANCE_SECTIONS.md` for the subsystem map.

## 2026-08-02 — retained tree becomes the single render fingerprint pass

area: retained tree, render objects, display list (N)

`RetainedNodeSnapshot` now owns the detailed render fingerprint alongside its
layout, style, attribute, child, and state fingerprints. When the broad retained
diff marks a node, that same visit computes the paint-slot delta and publishes
the authoritative `RenderObjectDirtySummary` plus dirty `NodeId` set. The shell
no longer owns a parallel `RenderObjectTree`, its duplicate node map/child-id
storage, or its second full-tree traversal. The retained style and attribute
fingerprints were extended to cover background paint, shadows, filters, and
direct accessibility metadata so every render input reliably opens the detailed
paint diff. Existing display-list sparse entry reconciliation consumes the
retained result unchanged; structural updates retain its full fallback.

**Measured.** Release under `nix develop` (rustc/cargo 1.94.0), three
interleaved runs of 2,000 non-structural frames on a 1,365-node five-way tree,
alternating one deep text leaf between two values. The legacy control performs
the retained fingerprint walk followed by the independent render-object map
walk; the new path performs one retained walk and computes the detailed render
fingerprint only for broadly changed nodes. Separate passes took
0.727–1.272s; the single pass took 0.675–1.177s, a 1.077–1.085x improvement.
The checked `retained_single_fingerprint_speedup` gate requires 1.05x.

**Verified.** A parity regression compares the retained-owned dirty summary and
node set with the former render-object implementation across isolated and
simultaneous geometry, material, text, and accessibility changes. The 47-test
invalidation suite, 24 active retained-tree tests, and 13 active render-object
tests pass.
Per-node scoping of the retained tree's own traversal and wider generation
shortcuts remain in the next backlog item.

## 2026-08-01 — affected static template re-evaluation

area: template evaluation, retained render pipeline

Direct service-field updates now carry the exact `NodeId` set from
`NodeServiceFieldDependencies` into `narrow_script_update`. The compiler walks
only the affected nodes and their ancestors, reusing clean native subtrees via
the widget tree's copy-on-write payloads. Component references still execute
their normal resolver so occurrence identity and memo side effects remain
authoritative. The static-shape eligibility check is cached at component
construction and source reload rather than scanning the AST on each update.

Dynamic `{#if}` / `{#for}` / slot templates and surfaces with `render()` hooks
stay on full evaluation because their structural and indirect state
dependencies are not represented by the node service-field index. The service
diff now also uses the normalized service name (`audio`, not `mesh.audio`),
fixing the prior mismatch between event fields and dependency keys.

**Measured.** Release under `nix develop` (rustc/cargo 1.94.0), three repeated
runs of 100 updates on a statically shaped 1,026-node surface with one direct
`audio.percent` expression and 1,024 clean text siblings. Each run alternated
full and selective updates. Full template evaluation plus the complete
layout/render/present pipeline took 5.090–6.205s; affected evaluation took
5.001–6.070s, a 1.018–1.030x end-to-end improvement. The checked
`affected_template_eval_speedup` gate requires 1.01x; its structural regression
also proves at least 1,024 clean nodes reused their authored payloads.

**Verified.** The focused narrow-script suite passes 11 tests with 3 release
benchmarks ignored. Dedicated regressions cover direct-field output and reuse,
dynamic-structure fallback, render-hook fallback, retained scoped diffing, and
pixel equivalence in the benchmark control. The frontend compiler suite reports
62 passed, 1 pre-existing shipped-navigation fixture failure, and 20 ignored.

## 2026-08-01 — retained-update inline scratch revalidation rejected

area: retained render tree (N)

A stale backlog item caused the 2026-07-28 `SmallVec<[&WidgetNode; 8]>`
candidate to be revalidated after it had already been rejected. The inline
buffer removed one candidate-list allocation per sparse update, but did not
produce a stable end-to-end frame win. The candidate was reverted again to the
fresh `Vec`; early returns remain local and cannot retain borrowed tree nodes.
This entry reaffirms the existing 2026-07-28 rejected-experiments row rather
than superseding it.

**Measured.** Release with allocation profiling under `nix develop`
(rustc/cargo 1.94.0), three repeated runs of 100,000 one-leaf-dirty updates on
a 13-node tree, using ten alternating 10,000-frame batches per run. The fresh
`Vec` took 208.536–214.576ms and made 200,000 allocations; inline `SmallVec`
took 199.644–206.299ms and made 100,000 allocations, a noisy 1.011–1.075x.
Two of three runs missed the proposed 1.05x gate, consistent with the earlier
40-node result of 1.005x, so the allocation reduction is not a reliable frame
improvement.

## 2026-07-31 — style diagnostics reuse the retained generation

area: style diagnostics, retained invalidation

Diagnostic-enabled rebuilds no longer traverse the complete widget tree to
hash tag, class, id, module, state, and child inputs after the normal restyle.
The diagnostic pass now runs after the authoritative retained-tree diff and
keys its reuse decision on that generation together with the style-rule
generation, resolved props, and container dimensions. Module identity joined
the retained attribute fingerprint because it affects module-scoped theme
defaults and was the one former diagnostic input not already represented by
the retained snapshots. Source/theme cache resets still clear the diagnostic
gate, and the first rebuilt tree still records diagnostics.

**Measured.** Release under `nix develop` (rustc/cargo 1.95.0), five repeated
runs of 2,000 unchanged diagnostic-enabled rebuild gates over a 156-node tree.
Both sides include the existing retained-tree diff. The legacy path plus the
extra full-tree fingerprint took 336.331–339.755ms; the retained-generation
path took 271.427–275.034ms, a 1.235–1.250x improvement. The checked
`runtime_style_diagnostic_generation_speedup` gate uses a 1.20x baseline with
5% tolerance.

**Verified.** Focused tests prove retained generations change for tag, class,
id, state, module, and structural inputs; the independent fingerprint fields
cover rules, props, and both container dimensions. The module-identity
regression directly checks the retained attribute fingerprint. The full shell
suite reports 590 passed, 19 failed, and 123 ignored; the failures are
outside the new gate in real-surface fixtures, interaction/reflow expectations,
profiling proofs, and backend debug state; all new diagnostic-generation tests
pass.

## 2026-07-31 — style caches use bounded eviction

area: style resolution, cache tail latency

The inline-style parse cache, shared theme-default revision and entry caches,
and lowered theme-declaration cache now evict one least-recently-used entry at
their existing bounds. Capacity churn no longer clears unrelated hot styles.
The shared O(1) LRU gained mutable lookup so nested revision caches update
recency without removing and reinserting values. Lowered declarations retain
their source defaults and validate them on lookup, preventing allocator address
reuse from turning a retained pointer-key entry into a stale hit.

**Measured.** Release under `nix develop` (rustc/cargo 1.95.0), five runs of a
300-frame inline-style churn workload with 96 hot and 12 rotating declarations
per frame at capacity 128. Flush-all p95 was 335,936–341,872ns; individual LRU
p95 was 46,295–49,856ns, a conservative 6.74x improvement. The checked
`bounded_style_cache_p95_speedup` gate uses a 5.00x baseline with 30% tolerance
(minimum 3.50x).

**Verified.** The capacity regression covers inline entries, shared-theme
revision and per-revision entries, and lowered declarations, proving that a
refreshed hot entry survives while the oldest cold entry leaves. The elements
suite reports 207 passed, 2 failed, and 56 ignored; both failures reproduce in
the current baseline (`indexed_theme_defaults_reuse_lowered_declarations_per_revision`
expects the reverse of declaration insertion order, and the shipped navigation
hover fixture expects a transform no longer present in its source).

## 2026-07-31 — share compiled frontend modules across surface instances

area: frontend catalog, shell component lifecycle

Catalog entries and surface components now retain a copy-on-write `Arc` handle
to their immutable `CompiledFrontendModule`. Multiple profile roots no longer
clone compiled templates, scripts, or style rules; a source reload compiles one
replacement and publishes it in the next catalog generation, leaving prior
snapshots valid until their live surfaces adopt the change. Test fixtures keep
their concise manifest setup through copy-on-write mutation.

**Verified.** `cargo check -p mesh-core-shell` and `cargo test -p
mesh-core-shell --lib --no-run`; the catalog regression asserts that a cloned
top-level surface entry and its catalog entry dereference to the same compiled
module. The release-only `shared_compiled_handle_clone_beats_deep_clone` gate
pins the ownership improvement against the former deep-clone operation.

## 2026-07-31 — graph diagnostics parse each `.mesh` source once

area: module graph diagnostics

The frontend authoring scan now parses each source once, then shares that
component AST across static icon, translation/event, and keybind extraction.
Standalone extractors retain their parse-own-source API for targeted tests.

**Measured.** Debug `shipped_module_luau_scan_cost`, 38 shipped `.mesh` files
(7,876 lines), one sample: legacy triple parse 1.812s versus shared parallel
parse 519.7ms (3.49x). The gate verifies equal extracted facts (139).

## 2026-07-31 — retained `NodeId` collisions fail safely in release

area: retained render tree

The retained tree's identity index is keyed by a hash-chained `NodeId`. Two
live nodes with the same value were guarded only by `debug_assert_ne!`, so a
release build could overwrite one snapshot with the other. The traversal epoch
check is now an unconditional assertion, making the impossible identity
violation fail with its node id/key diagnostic in every build instead of
silently aliasing cache entries. The test-only snapshot collector uses the
same unconditional check.

**Verified.** The forced root/child collision regression passes in both debug
and release: `cargo test -p mesh-core-shell --lib
retained_update_rejects_duplicate_live_node_ids_in_release_too` and `cargo
test -p mesh-core-shell --release --lib
retained_update_rejects_duplicate_live_node_ids_in_release_too`.

## Rejected experiments — do not retry without new evidence

Each of these was prototyped, measured, and reverted. Full context lives in the
section noted.

| Date | Experiment | Section | Result |
| --- | --- | --- | --- |
| 2026-12-16 | Compile every local component's Luau bytecode on rayon at mount, ahead of the first paint | startup | Headless glass, profiling build: glass-bar first `component.paint` 161–192 ms vs 135–186 ms without. See "Switch candidates start at request; GPU worker starts at connect" |
| 2026-12-16 | Lift the two-arena malloc cap, or pad the heap top (`M_TOP_PAD` 64 MiB), for the first paint | startup | Headless glass, profiling build, 3 alternating runs: bar paint 145–180 vs 135–175 ms (default arenas) and 123–172 vs 150–162 ms (top pad); within noise |
| 2026-12-16 | Run deferred declared-icon checks on a thread spawned at mount | startup | Headless glass, profiling build, interleaved: exec → all visible painted 1188–1232 ms vs 1040–1114 ms when the checks start after the first paint; the cold XDG lookups compete with the first frames' resource jobs. See "Declared-icon checks … leave startup and switch paths" |
| 2026-12-14 | Full Luau collection of the shared frontend realm during idle reclaim | memory | Headless Desk → Glass → Desk ×2, profiling build, two sessions: the realm held only 3.2–8.7 MB and two collections freed 0.02–1.2 MB in 2–7 ms; RssAnon after two trips 180.0–184.0 MiB vs 172.2–173.6 without. Round-trip retention is not Luau garbage |
| 2026-12-13 | mimalloc as the Rust global allocator (default and with immediate purge) | memory | Headless Glass, release: glibc 287/409/351 MB (settled/after debug overlay/after switches), mimalloc 499/624/598, purge-tuned 302/423/391 |
| 2026-12-13 | Replace glibc malloc with jemalloc or mimalloc (`LD_PRELOAD`) to return free heap | memory | Headless Glass, release, settled/after debug-overlay cycle/after four switches: glibc 228/341/302 MB, jemalloc 274/383/338 MB; mimalloc crashed at start when preloaded |
| 2026-12-09 | Closed-form `pow` for circle/squircle bezels; skip specular `pow` for circles; `tilt^5` by multiplication | rendering | Same-process SkSL variants on the 860x90 Liquid dock lens, release, 3 runs: 16.5–17.8 ms vs 16.2–17.7 ms. The closed-form profile drifts 3 levels from the `pow` reference (`refracted_bezel_matches_reference_on_sharp_color_boundaries` allows 1). A separate-binary A/B (17.4 → 14.2) was a build artefact. Reverted; lens tiles landed instead |
| 2026-12-09 | Bake `glass_tone` into the prepared wallpaper copy | rendering | Removing the per-sample tone saves 3.5–4 ms of 17 ms on the dock lens, but toning before bilinear refraction differs by up to 35 levels at sharp edges for blur ≤ 1 px (≤ 1 at blur ≥ 6 px), adds 20–40 MiB of copies and pushes Liquid's working set to about 119 MiB, over the 96 MiB budget. Reverted |
| 2026-12-09 | Skip the reflection sample where its weight is zero | rendering | Already the case: the `m2 > 0` guard matches zero weight. Reflection 0 vs 0.7 costs the same (16.7–18.3 vs 16.9–18.4 ms on the dock) |
| 2026-12-09 | Settle offscreen effects only on hidden components that received the event | service delivery | The tail measured 12.4–24.9 µs per update in `glass_service_delivery_profile` (8 hidden components, release, shell-thread CPU), under 1% of 2.0–3.9 ms deliveries. A safe version must still settle components with pending effects; not implemented |
| 2026-11-06 | Always-on per-consumer pending resource counters | rendering | Reverted: three alternating debug samples of `resource_completion_fanout_profile` were 16.359–17.672 ms baseline and 17.494–19.227 ms with counters. Trace readiness needs an opt-in or cheaper design. |
| 2026-11-06 | Retain complete component restyle-rule cache across theme changes | frontend styling | Reverted: selector-state, layout-state and animation summaries in that cache depend on the active theme. See the 2026-11-06 correction below; source rules must be separated from theme-derived summaries first. |
| 2026-08-01 | Revalidate `SmallVec<[&WidgetNode; 8]>` for scoped retained-update candidates | N | Halved measured allocations on a 13-node sparse frame, but only 1.011–1.075x over three runs and missed the 1.05x gate twice; reverted again |
| 2026-07-03 | Component-local copied tracked-field summary for the service event gate | C | Only 1.1x (2.544ms → 2.221ms/100k) and refresh had to clone tracked maps; shell-side subscription index is the viable design |
| 2026-07-03 | Fractional-scale physical-damage rect fix | D | Byte-for-byte correct but no CPU-side win (28.066ms vs 28.367ms one-box); revisit with compositor/upload damage instrumentation |
| 2026-07-04 | Fuse surface + child enter/exit class annotation into one full-tree traversal | D | 0.6x — 87.249ms fused vs 52.903ms targeted walks; fusion must not scan unrelated branches |
| 2026-07-04 | Retain/clear scratch `node_map`/`text_nodes` allocations in layout | F/T | 0.99x (77.502ms vs 77.033ms); full style sync dominates |
| 2026-07-04 | Render-object child IDs `Vec` → `SmallVec` | D | Slower (11.285ms Vec vs 21.992ms SmallVec) |
| 2026-07-04 | Private Lua-table cache for scalar `self.storage` reads | I | 0.8x (50.238ms vs 39.202ms); extra Lua lookup outweighed saved Rust work |
| 2026-07-05 | `Arc<str>` for display payload strings | I | 6.6% regression on two-string payload clone (67.591ms vs 63.400ms/5M); atomics on every command clone |
| 2026-07-05 | One full-tree inherited-state walk replacing per-key closing-popover searches | J | Slower for the realistic small-key case (1.035s vs 855.098ms/2k) |
| 2026-07-05 | `SmallVec` for `RenderObjectTree` child ids | N | Regressed the six-child case 28.448ms → 37.879ms; retained-`Vec` clear/refill won instead (4.2x) |
| 2026-07-10 | `Vec::drain` instead of the `VecDeque::from` adapter for emitted requests | V | 0.9x (82.505ms vs 74.102ms/1M four-request batches) |
| 2026-07-12 | Scratch `PixelBuffer` reuse for rotation transforms | P | 341.011ms scratch vs 2.586ms fresh alloc+clear over 2M 96x64 buffers; fresh zeroed allocation is much cheaper |
| 2026-07-12 | Hand-rolled inline clip/layer stacks in the Skia backend | P | 350.183ms inline vs 31.812ms `Vec` over 8M batches; later solved with `SmallVec` (2026-07-13) |
| 2026-07-12 | `tree.style(id) == new_style` equality guard before Taffy `set_style` | T | Slower than unconditional `set_style` (51.642ms vs 46.115ms); needed the retained dirty-bit feed, which landed 2026-07-12 |
| 2026-07-15 | Rust recursive detached-Lua-table cache for nested storage reads | I | Regressed 1.221s current to 1.815s cached over 100k reads (0.67x); deep-copy construction outweighed saved conversion/locking |
| 2026-07-15 | Luau `table.clone` plus recursive array replacement for nested storage reads | I | Regressed 1.237s current to 1.611s cached over 100k reads (0.77x); exact detached-value semantics still require too much table reconstruction |
| 2026-07-28 | `SmallVec<[&WidgetNode; 8]>` for scoped retained-update candidates | N | Removed one allocation per sparse update, but the complete 40-node path improved only 1.005x (63.918ms → 63.631ms/50k); prototype reverted |
| 2026-07-30 | Downsample → blur → upsample image-filter chain for `filter: blur()` layers | P | Slower at every radius (512x512 layer, 200 frames: r8 254ms full-res vs 562ms quarter-res; r32 287ms vs 479ms; r64 310ms vs 488ms). Skia's raster blur already resamples internally for wide kernels, so an explicit chain only adds two transforms and an intermediate. The `downscale` setting was removed rather than shipped as a slower default |
| 2026-09-30 | Borrowed keys + multiply-rotate hasher in `validate_widget_tree` | — | Audio poll 3.03–3.07ms vs 3.03–3.10ms (300 events × 3); the per-build validation walk is not hash-bound enough to show. Reverted |
| 2026-09-30 | Full-restyle `StyleShareCache` reusing cloned `ComputedStyle`s by node inputs | E | 99.3% hit rate but no frame win: 15.51–15.91ms before vs 15.13–16.07ms after on `appearance_frame_cost_profile`; key hash/compare plus a full style clone costs as much as resolution. Archived on local branch `archive/style-share-cache` |
| 2026-10-18 | Separate `Value::hash`/`RandomState` pass for validated backend state | runtime boundary | Unchanged 128-row, 12,626-byte snapshots, release, 2,000 iterations: 177.458–314.765 ms baseline vs 226.492–274.504 ms candidate over two attempted runs. Missed the 1.05x gate (1.15x then 0.78x); replaced by a fingerprint fused into validation's serialization pass |
| 2026-10-18 | Early return for the flat interior of the liquid-glass SkSL lens | rendering | Release, three interleaved runs of ten rounded 180×40 pills: 9.269–9.338 ms baseline vs 10.524–10.660 ms candidate (0.87–0.89x). One 360×240 card probe reached only 1.08x, missing the 1.2x gate. Reverted; unrefracted wallpaper image-shader fast path retained |
| 2026-10-18 | Clip-invariant rounded shapes: one tinted A8 image per corner, full runs in the body path, region under a canvas translate, device-space cached regions, region boundary path | rendering | Release microbenchmark, 300 translucent 80×26 radius-8 fills: 2.5 / — / 1.23 / 1.37 / 1.39 ms vs 1.23 ms for the shipped region + single `draw_atlas` (direct `draw_rrect` 0.79–0.84 ms). Body-path runs cost about 10% end to end on appearance paint. Per-corner images also left a 1/255 seam against solid fills |
| 2026-10-18 | FNV-1a fingerprint fused into bounded JSON serialization | runtime boundary | Three controlled first-sample attempts on unchanged 128-row / 12,626-byte state, release, 2,000 iterations: 178.085–191.996 ms baseline vs 202.623–204.492 ms fused (0.87–0.95x); each failed the 1.05x gate. Reverted; fast keyed `ahash` over the typed value is the measured alternative |
| 2026-10-18 | `Arc<[TransitionStyle]>` with a shared default instead of `Vec` in `ComputedStyle` | style | Appearance service frame restyle 2.673–2.723 ms vs 2.672–2.705 ms without it (three runs each, release): no measurable change. The one-entry default `Vec` clone is not a restyle cost driver. Reverted |
| 2026-10-18 | Finalized memo styles while retaining compiler preliminary layout | component memo | Release, 550-node Appearance, three interleaved unpinned 60-update samples: 10.665–11.395 ms/frame baseline vs 25.345–26.575 ms/frame prototype; intrinsic shaping/font fallback returned in compiler layout. Final implementation defers that pass |
| 2026-10-20 | Pin raster replay uploads by retaining `TextureFromImage` aliases | GPU residency | Rejected by backend-texture identity test before timing: the API creates uncached uploads; aliases do not pin the picture playback cache. Use immutable raster/page identities and Ganesh cache headroom |
| 2026-10-28 | Preallocate Luau host environment/API/self table capacities | frontend setup | Three alternating release pairs, 1,000 context initializations: before median 110.206–116.736 ms vs candidate 113.892–115.791 ms; no repeatable improvement. Reverted; attribution workload retained |

## 2026-07-30 — element `filter: blur()` subtree layers

Workload: release `cargo test -p mesh-core-render --release -- blur_layer_pass_cost
--ignored`; a 512x512 surface whose 420x420 blurred subtree holds 16 children,
200 repaints of the full retained command list per sample.

| Configuration | 200 frames | Per frame |
| --- | --- | --- |
| Same tree, no `filter` | 9.049ms | 0.045ms |
| radius 8, 1 pass (shipped default) | 253.841ms | 1.269ms |
| radius 32, 1 pass | 335.039ms | 1.675ms |
| radius 64, 1 pass | 327.557ms | 1.638ms |
| radius 8, 2 passes | 704.624ms | 3.523ms |
| radius 32, 2 passes | 963.720ms | 4.819ms |
| radius 64, 2 passes | 1.142s | 5.711ms |

Two things this pins down. **Radius is nearly free, layers are not**: going
from an 8px to a 64px kernel costs 1.3x, while adding the layer at all costs
28x over the unfiltered tree — the offscreen allocation and composite dominate,
not the convolution. That is why the cap that matters is on nesting depth
(four) and why damage is expanded to the whole layer rather than subdivided.
**Passes cost what they say**: a second pass is 2.8-3.5x, so the shipped
default is one and `shell.render.blur.passes` is an opt-in for smoother
falloff, not a default worth carrying.

The gate `blur_layer_pass_cost` asserts the shipped default stays the cheapest
configuration at each radius.

## 2026-07-16 — completed performance checkpoints archived from `todo.md`

The active backlog was cleaned after the following checkpoints passed their
correctness suites and release performance gates. This section preserves the
completion evidence that was removed from `todo.md`.

### L — measurement, live diagnostics, and regression gates

- The canonical profiling catalog now includes idle, pointer move, text
  update, scroll, icon grid, animation, theme reload, and resize workloads.
- The native per-surface HUD paints the last 16 frame samples, redraw and dirty
  counters, retained-entry rebuilds, damage area, full-damage warnings, and
  HiDPI-aware paint flashing without perturbing text/glyph caches. Its release
  gate measured 201.31us per observed 640x80 frame, including save/restore.
- Profiling snapshots expose a deterministic cumulative top-10 attribution
  list for component-instance builds, matched style rules, and primitive,
  text, icon, control, and scrollbar paint classes. The profiling-off paint
  path retains its original clock-free loop; style resolution performs no
  clock reads and only one profiling option check per node.
- `wasted_work_avoided` counts memoized component builds and empty interaction
  restyles. Existing retained-paint metrics report skipped pixels and filtered
  commands.
- `mesh.debug.profiling_stream` remains bounded and order-stable, exports
  Chrome-trace/Perfetto complete events, and deduplicates surface samples from
  shell roll-ups.
- CI now runs `tools/check-performance` in Nix against
  `config/performance-baseline.tsv`. The completion run passed all gates:
  template dependency lookup 20.263x, unbound handler dispatch 105.844x,
  sparse versus full handler repaint 2.180x, handler expression reuse 1.371x,
  and native HUD 201.31us/frame.

### B/E/I — narrow invalidation, restyle, and component reuse

- Handler-driven public-member writes retain the members read by evaluated
  full-Luau template expressions. Unobserved writes update script state without
  rebuilding or painting; visible writes enter the retained narrow-script path
  and preserve sparse display-list damage. Structural changes still promote to
  the authoritative full-tree fallback. The final 200-update release gate
  measured zero paints for the unbound member and a 105.844x speedup over the
  rendered-member path.
- Template dependency probes moved from a Lua aggregate table to the Rust
  expression cache. One million probes measured 254.8ms through Lua versus
  12.57ms through Rust (20.263x).
- Interaction restyles use selector dependency bits for every supported pseudo
  state, root-to-leaf hover-path tail diffs, and direct retained node IDs.
  Background-only targeted changes avoid descendant rule resolution unless an
  inherited text field changes. A 2,049-node benchmark measured 550.6ms full
  descendant resolution versus 24.9ms targeted (22.1x); direct deep-node scope
  conversion measured 94.99us versus 9.93ms walking (104.6x).
- Component memoization now assigns source-stable occurrence identities to
  repeated local/import aliases and positional identities to loop instances.
  Each occurrence owns an independent runtime, handler namespace, generation,
  and memo entry. Four 200-frame runs over 12 repeated instances measured
  1.63-1.66x end-to-end with all 2,400 expected hits per run.

### D/N/P/T/U — retained render, layout, popup, and damage work

- Runtime-state annotation and post-order overflow processing were fused into
  one finalization traversal. A 1,365-node, 2,000-pass release benchmark
  measured 271.5ms separate versus 219.2ms fused (1.2x).
- Structural layout reconciles keyed nodes in the per-surface `TaffyTree`,
  preserving IDs and cached layout across insertion, removal, and reorder. A
  1,365-node, 200-reorder benchmark measured 148.3ms rebuilding versus 67.5ms
  retained (2.2x), with identical geometry.
- Promoted child surfaces own origin-aware retained display lists, consume
  local damage for clipped clears/replay, expand backdrop-filter damage, and
  forward the same rectangles to presentation. A 61-node popup measured
  38.0ms immediate versus 30.9ms retained (1.23x); sparse one-descendant paint
  measured 17.5ms versus 4.83ms (3.61x). Independent subtree generations also
  reduced 10,000 unrelated parent-frame cache checks from 4.290ms and 10,000
  clears to 3.562us and one clear.
- Fractional-scale logical damage now maps to physical edges with floor/ceil
  rules shared by painting and Wayland presentation. At 1.5x on 1920x1080,
  100 release uploads measured 70.4ms full-buffer copying versus 9.5us sparse
  copying (7,413x), with the physical 37x31 damage rectangle verified at both
  boundaries.

### B/C/S/U/V — dispatch, contracts, input identity, and startup

- Local, imported, and slot instance paths are interned as shared `Arc<str>`
  values and reused by runtime lookup, bindings, portals, memo generations, and
  handler dispatch. Scheduled handlers precompute their full target; 5.12M
  due-handler preparations measured 351.4ms formatted versus 207.8ms cached
  (1.7x), while borrowed root dispatch measured about 1.3x faster.
- Shell service delivery uses a dirty-refresh subscription index rather than
  acquiring every component mutex. The 20,000-event/256-component workload
  measured 202.8ms scanning versus 20.3ms indexed (about 10x); a later fresh
  validation measured 204.4ms versus 15.3ms (13.4x).
- Contract validation caches compiled field types and event-name maps by
  resolved contract identity. Validating 100,000 payloads against a 64-event
  contract measured 23.5ms scanning versus 10.7ms cached (2.2x).
- Presentation and shell input routing share `Arc<str>` surface IDs. Cloning
  two million representative IDs measured 10.74ms owned versus 6.57ms shared
  (1.6x); moving the shared ID through 500,000 split/route events measured
  8.89ms versus 10.18ms allocating (1.15x).
- Installed-graph and legacy discovery parse ordered manifests in parallel.
  The exact 17 shipped manifests measured 2.60-2.86x faster for the manifest
  stage with identical IDs, paths, sources, and diagnostics. The complete
  installed-graph startup improved only 1.01-1.02x because validation and graph
  assembly dominate, which is the recorded whole-system result.

### M — composition correctness and allocation cleanup

- Template `and`/`or` now follows Lua: operators short-circuit, return operand
  values, only `false` and `nil` are falsy, and `and` binds tighter than `or`.
- Runtime prop publication borrows unchanged host JSON, local component style
  cascades and selector indexes are cached, validation/CSS projection borrow
  source values, and matched-call/slot buffers reserve known capacities.
  Representative subpath measurements were 3.6x for the unchanged prop gate,
  1.7x for borrowed nested-value conversion, and complete elimination of
  repeated 64-rule cascade preparation.
- Duplicate service-field reads check the observed set by borrowed `&str`
  before allocating. One million duplicate reads measured 31.5ms
  allocate-before-insert versus 16.5ms borrowed (1.9x).

### R — one Luau VM per execution thread

- The four-slot VM pool and per-surface VM construction were replaced by one
  lazily initialized sandboxed Luau realm per execution thread. Frontend
  surfaces, embedded component instances, standalone contexts, and backend
  contexts clone a cheap handle to that realm; each `ScriptContext` retains a
  distinct `_ENV`, so globals, host channels, interface subscriptions, and
  live bindings preserve their existing isolation semantics.
- Context teardown explicitly clears the `_ENV` and its metatable before
  releasing handles. A two-wave, 64-context regression test forces full Lua
  collection and verifies that dead environment graphs do not accumulate in
  the long-lived thread realm.
- The release benchmark includes the first real VM initialization for a fresh
  thread, not only steady-state clones. Creating 256 fresh sandboxed realms
  measured 14.45ms versus 454.7us for one thread realm plus 255 clones (31.8x).
  Thirty-two fresh realms used 10,903,040 bytes of Lua heap versus 340,720 bytes
  for the shared realm (32.0x less aggregate heap). The checked CI baseline now
  includes `thread_vm_checkout_speedup`.

## 2026-07-14 follow-up — five measured hot-path changes

- Retained narrow/layout analysis caps its initial result-set capacity at 256;
  a 4,096-node release microbenchmark measured 2.327s growing versus 2.238s
  reserved (1.04x), avoiding unbounded sparse-frame over-allocation.
- Surface shortcut resolution retains the preformatted accessibility index;
  1,000 release probes measured 3.297ms rebuilding versus 2.4µs borrowing
  the cached map.
- Element-metrics publication moves the refs JSON value into script state after
  borrowing it for the live proxy, eliminating a full snapshot clone; 20,000
  256-entry release snapshots measured 1.601s clone versus 996.7ms move (1.6x).
- Scroll overflow annotation reserves the reusable root key-path buffer;
  20,000 release passes measured 796.1ms unreserved versus 769.5ms reserved
  (1.03x).
- Service-field reverse dependencies use a nested borrowed lookup instead of
  allocating a `(String, String)` key per query; 1M release lookups measured
  33.7ms tuple allocation versus 27.7ms nested lookup (1.2x).

## 2026-07-14 follow-up — retained/render scratch reuse

- Clean `RenderObjectTree` updates now skip the full stale-entry scan when the
  visited count and retained map length prove that no structure changed; a
  4,096-entry release benchmark measured 65.3µs retain scanning versus 10.7µs
  conditional skip (6.1x).
- Retained display-list dirty-ancestor collection reuses its path vector and
  ancestor set; 50,000 sparse release walks measured 6.39ms fresh versus
  4.38ms reused (1.46x).
- Animation passes reuse the live-key sets and previous-style snapshot map;
  release benchmarks measured 2.35x and 1.68x versus fresh allocations.
- Element-metrics publication reuses the ref-name → node-key map backing
  storage between paints; 20,000 512-entry release maps measured 1.368s fresh
  versus 719ms reused (1.90x).
- The shell service-delivery index now starts dirty so its first event lazily
  builds from the registered component set instead of being dropped, then the
  built index is marked clean. A fresh release validation measured 204.4ms
  full scan versus 15.3ms indexed across the existing 20,000-event/256-component
  workload (~13.4x) while the accepted-delivery regression test passes.
- Unchanged embedded-component prop publication now borrows host-owned JSON
  values, cloning only when a prop changes. A 100,000-write release benchmark
  measured 15.5ms for the owned unchanged gate versus 4.3ms for the borrowed
  gate (~3.6x); eager Lua writes measured 130.3ms.
- Local component style cascades now cache the merged host/component rule
  vector and its selector index per host-module/alias pair. Over 20,000
  iterations of a 64-rule cascade, rebuilding took 706.0ms while borrowing the
  prepared entry took 10.7µs (~66,069x for the eliminated preparation work).
- Runtime validation and CSS projection convert JSON props by reference rather
  than deep-cloning values that the caller retains. A 20,000-iteration nested
  value benchmark measured 418.9ms owned versus 247.1ms borrowed (~1.7x); CSS
  projection maps also reserve their declared prop count up front.

## 2026-07-15 — canonical profiling workloads

- The typed debug benchmark contract now exposes idle, pointer move, text
  update, scroll, icon grid, animation, theme reload, and resize profiles with
  stable shipped targets and stage priorities. Inspector fallback rows and IPC
  scenario parsing use the same IDs; existing interaction scenarios remain for
  compatibility. Profile guidance requires a fresh profiling session per
  workload so accumulated summaries remain comparable.

## 2026-07-15 — cached runtime diagnostic class tokens

- Runtime style diagnostics now resolve live `WidgetNode`s directly through
  their restyle-populated class-token cache instead of splitting the `class`
  attribute into a fresh `Vec<String>` for every rebuilt node. The indexed
  allocating and cached paths have parity coverage. A release benchmark over
  200,000 diagnostic resolutions measured 79.0ms for per-node splitting versus
  55.0ms for cached node tokens (1.44x faster for the diagnostic-resolution
  subpath).

## 2026-07-15 — parallel diagnostic, handler, and popup invalidation wave

- Unchanged rebuilds now fingerprint runtime style-diagnostic inputs (rule
  generation, selector-facing tree, surface props, and container dimensions)
  and skip the second full style-resolution traversal when they match. A
  156-node release benchmark over 2,000 unchanged rebuilds measured 172.7ms
  full re-resolution versus 19.8ms for the fingerprint gate (8.7x; repeat runs
  ranged from 8.7x to 9.2x).
- Ordinary handler graph namespacing now constructs the embedded-instance
  prefix once per traversal and appends raw handler names with exact capacity.
  A 1,000-node release benchmark over 200 traversals measured 79.6ms formatting
  each complete handler versus 31.8ms with the shared prefix (2.50x; repeat
  2.53x).
- Retained paint subtrees now expose independent generations, allowing promoted
  child surfaces to remain cached across unrelated parent/sibling updates. A
  160x90 release lower-bound benchmark across 10,000 parent frames measured
  4.290ms and 10,000 clears using the broad generation versus 3.562us and one
  clear using the popup subtree generation (~1,204x for the gate plus avoided
  clear). Popup-descendant changes still advance the child generation.

## 2026-07-15 — retained popup replay and root dispatch borrowing

- Promoted child targets now own bounded, origin-aware retained display lists
  and replay their command stream instead of using the immediate tree painter.
  Pixel parity is covered. A 61-node popup across 400 root-opacity transition
  frames measured 38.0ms immediate versus 30.9ms retained (1.23x); a sparse
  one-descendant material workload measured 17.5ms versus 4.83ms (3.61x).
- Plain root handler dispatch now borrows the surface instance ID for runtime
  lookup and allocates it only when published events or live-binding neighbors
  need post-dispatch processing. Two 2M-lookup release runs measured
  41.4ms/41.0ms owned versus 30.9ms/31.4ms borrowed (1.34x/1.30x).

---

## Non-performance completed items

### Codebase cleanup — markup `{...}` as full Luau (completed 2026-07-05)

- [x] **Evaluate markup `{...}` as full Luau in the component instance
      environment.** The authoring contract is that braces contain a
      value-producing Luau expression in the same lexical/runtime scope as the
      component `<script lang="luau">`, including private locals, functions,
      standard operators, and `{#for}` locals. Today
      `frontend/compiler/src/expr.rs` is a hand-written subset evaluator and the
      compiler receives only a `VariableStore` JSON snapshot, so valid Luau is
      rejected or evaluated with divergent truthiness/`and`/`or` semantics.
      Compile/register expression closures inside the component script chunk
      itself (a second chunk sharing `_ENV` cannot see lexical locals), thread
      closure invocation through the tree-build/composition boundary by
      component instance key, pass `{#for}` locals as invocation bindings
      without mutating persistent globals, and isolate the legacy evaluator to
      VM-less preview/tooling paths.
      Completed 2026-07-05: runtime creation collects each component's template
      expressions and compiles them into closures appended to that component's
      Luau chunk, preserving lexical access to private locals/functions. Tree
      rendering invokes closures through the owning instance runtime; loop
      locals are supplied through a temporary locals-first function
      environment. Text, attributes, conditionals, loop iterables, component
      props, and handler-call arguments use typed VM results. The legacy
      evaluator remains only as a VM-less preview/test fallback. The markup
      preprocessor is now quote-aware inside brace expressions, including
      nested double-quoted Luau strings.

---

## Performance sections — archived detail (as of 2026-07-13)

## Performance — remaining open items

Items owned by a milestone are listed with their milestone reference.

### P0 — scheduling and invalidation (→ v1.18 / v1.19)

- [ ] Narrow script/service invalidation below tree-rebuild + pixel repaint; add typed state dependencies → v1.18
- [ ] Avoid full-tree restyle for safe interaction changes; use selector-dependency analysis → v1.18

### P0 — scripting (→ v1.17)

- [x] One `mlua::Lua` VM per ScriptContext; moved to a per-thread VM with `_ENV`
      isolation and explicit environment teardown (completed 2026-07-16; see R).
### P1 — renderer hot paths

- [ ] Interaction frames still re-apply string style declarations per node (`apply_declaration_no_diagnostics` + theme defaults maps dominate the post-2026-06-10 toggle profile); folds into the typed/compiled declaration work → v1.23 and narrower invalidation → v1.18. Progress 2026-07-05: `StyleRuleIndex` now precomputes no-diagnostics declaration metadata for cached restyle paths, so interaction/restyle frames reuse support/profile/deprecated-token classification instead of repeating it per matched declaration. Added parity coverage for cached vs uncached declaration application and a release-only microbenchmark showing indexed declaration application at ~1.4x faster (156.3ms → 109.1ms for 200k iterations on the local profile run).
- [ ] Avoid flattening retained display-list subtrees into a new flat command buffer on each update; move toward segment/rope-style command storage → v1.21. Progress 2026-07-05: `RetainedDisplayList::update_inner` now detects unchanged display entries for the same root/surface before rebuilding paint subtrees, preserving the existing flat command arrays on no-op updates. Added regression coverage for zero subtree/command rebuilds on unchanged trees and a release-only benchmark showing unchanged update at ~2.6x faster than fresh flat rebuild (349.0ms → 922.3ms for 1k iterations on the local profile run).
- [ ] Replace per-node string/hash-heavy style matching with interned/typed node keys; remaining after first pass: interned tags, classes, attribute keys → v1.23
- [ ] Retain Taffy node state across layout passes; `build_taffy_tree` rebuilds a fresh TaffyTree every layout → v1.21
- [ ] Affected-subtree template re-evaluation: `narrow_script_update` rebuilds the full tree (full template eval) then diffs; use `NodeServiceFieldDependencies` to re-evaluate only nodes whose tracked fields changed → v1.27. Progress 2026-07-14: narrow and layout analysis now walk the retained slotmap directly instead of building a temporary fresh snapshot map; a same-run release benchmark measured 396.1ms map-based versus 317.1ms direct over 2,000 passes (1.25x). The larger affected-subtree re-evaluation remains open.
- [ ] Generation-aware retained-tree diff: `RetainedWidgetTree::update` FNV-hashes every node's style + attribute strings per paint; skip clean subtrees using dirty bits → v1.27
- [ ] Fuse the five per-frame `finalize_tree` annotation walks into one traversal; move hot annotations from string attributes to typed `WidgetNode` fields → v1.27

### P1 — backend modules

- [ ] Investigate `pw-dump --monitor` as a real volume event source for the pipewire-audio backend — `pw-mon` emits no `changed:` block for volume changes (verified with and without `--hide-params`), so the stream currently only signals client/object lifecycle, and volume detection leans on the safety poll
### P1 — presentation and memory (→ v1.20)

- [ ] Add performance profiles for canonical shell workloads (idle, pointer move, text update, scroll, icon grid, animation, theme reload, resize) → v1.21
### P2 — architecture

- [ ] Introduce interned `Symbol` / `TagId` types before further string-key cleanups → v1.23
- [ ] Add allocator-level profile mode (allocation counts per render pass) → v1.23
- [ ] Consider typed runtime node representation for hot paths (`WidgetNode` tag/attrs/content as strings today) → v1.23
- [ ] GPU rendering — after retained layout, smart invalidation, and damage tracking ship → v1.25

---

## Performance improvements — 2026-07-02 deep scan

Findings from a full-codebase performance scan (data handling, component
communication, events, rendering) motivated by the gap to QtQuick/webview-class
shells. Each item cites `file:line` as of this scan; reverify before editing.
Items that overlap an existing milestone entry above say so instead of
duplicating it.

### A. Data handling — Rust ↔ Lua boundary is JSON-shaped and clone-heavy

- [ ] **Per-paint element metrics: build → deep-compare → JSON→Lua convert,
      every frame.** `publish_element_metrics`
      (`shell/component/interaction_state.rs:41-65`) serializes _every keyed
      node_ to a `serde_json::Map` per paint, `set_host_value` deep-compares
      it, then `apply_element_metrics`
      (`scripting/context/runtime.rs:414-428`) converts the whole object to a
      Lua table **and** reinstalls bound element proxies — per frame, even
      when nothing scripted reads geometry that frame. Make `refs.<name>`
      reads lazy: keep metrics in a Rust-side store and resolve fields on
      `__index` (the proxy machinery already exists in `element_ref.rs`),
      publishing only a generation bump per paint; drop the eager
      `elements`/`refs` state tables or gate them on actual template reads.
      Progress 2026-07-02: the state-side deep-compare portion is removed for
      unchanged metrics via full-JSON fingerprints (see previous item), but
      eager JSON construction remains. Progress 2026-07-03: the scripting
      runtime now caches the last successfully installed refs fingerprint, so
      unchanged paints skip JSON→Lua conversion and bound-proxy reinstallation.
      A release benchmark over 20k unchanged publications measured 90.711ms for
      the eager path versus 0.140ms for the fingerprint-gated path (~647x
      faster). Rust-side tree walking/JSON construction and lazy `refs` field
      resolution remain open. Progress 2026-07-04: metrics publication is now
      gated by the retained-tree diff. Paint/style/state-only frames skip the
      Rust tree walk, JSON maps, fingerprints, runtime lock, and proxy update;
      layout, attribute, child, insertion, and removal changes still publish.
      A 1,365-node release microbenchmark over 2,000 unchanged passes measured
      23.236s for rebuilding snapshots versus 1.188us for the dirty-summary
      gate. Lazy field resolution remains open for frames where metrics really
      changed. Progress 2026-07-05: metric usage is now split between
      `elements` and `refs`, so ref/id-only components keep publishing the
      public `refs` table and live proxies without also building the all-node
      `elements` snapshot. A 341-node release benchmark over 2,000 changed
      publications measured 6.069s for collect-both versus 3.823s for
      refs-only (1.6x faster). Progress 2026-07-05: the collector now builds
      full JSON snapshots lazily only for nodes that actually publish to
      `elements` or `refs`, while reading scroll offsets directly for traversal
      through unpublished ancestors. A sparse-ref 341-node release benchmark
      over 2,000 publications measured 1.872s for eager per-node snapshots
      versus 205.920ms for lazy snapshots (9.1x faster). Progress 2026-07-13:
      element snapshot scroll fields now read the runtime's typed
      `WidgetNode::scroll_metrics` via `resolved_scroll_metrics()` instead of
      parsing `_mesh_scroll_*` attributes when typed metrics are present, while
      preserving the legacy attribute fallback. A release microbenchmark over
      2M scroll metric reads measured 106.047ms for attribute parsing versus
      6.085ms for typed metrics (17.4x faster for that snapshot subpath). Lazy
      field resolution remains open for frames where metrics really changed.
      Progress 2026-07-13: `element_snapshot_json` now builds the public JSON
      object directly instead of building an `ElementSnapshot`, cloning
      attributes into a `BTreeMap`, and serializing it back through serde before
      adding tag-specific fields. Parity coverage compares the direct builder
      against the old serde shape; a release microbenchmark over 200k input
      snapshots measured 530.347ms for the serde roundtrip versus 459.070ms
      direct (1.2x faster). Progress 2026-07-13: the public
      `element_snapshot()` path now clones the node attribute map directly
      instead of rebuilding it through iterator collection; a release
      microbenchmark over 500k 16-attribute clones measured 360.630ms for
      collect-clone versus 193.524ms for `BTreeMap::clone()` (1.9x faster for
      that snapshot subpath).
- [ ] **Stringly-typed template expression values.** `eval_expr` returns
      `String` for everything (`frontend/compiler/src/expr.rs:26,162`);
      numeric ops re-`parse::<f64>` both sides per evaluation
      (`expr.rs:197`), `if` conditions compare against `"false"|"nil"|""|"0"`
      string literals, and every result is stored as an attribute `String`
      that downstream code re-parses. Introduce a small typed value enum
      (bool/number/string) for compiled-expression evaluation and only
      stringify at the attribute boundary — this also removes false
      attribute-hash dirtiness from float formatting.
  - [x] 2026-07-04: compiled expression evaluation now carries an internal
        bool/number/string value enum through boolean operators, ternaries,
        comparisons, concatenation, translation, and JSON variable reads, then
        stringifies only at the public `eval_expr` boundary. Numeric JSON
        comparisons avoid per-evaluation string allocation and `parse::<f64>`.
        A release benchmark over 500k numeric comparisons measured 36.848ms for
        the old string-parse shape versus 29.394ms for typed comparison (1.3x
        faster).
  - [ ] Attribute storage remains string-based until the downstream
        `WidgetNode`/style contracts are typed.

### B. Component communication & input

- [ ] **Handler dispatch overhead per event.** `call_namespaced_handler`
      locks the runtimes mutex, allocates 3 Strings for namespacing, and
      unconditionally runs `resync_binding_neighbors` over every linked
      instance after each handler (`shell/component/runtime.rs:494-560`).
      Track "did a cross-`_ENV` write actually happen" (a dirty bit set by
      the live-binding `__newindex`) and skip neighbor resync when clean;
      intern instance keys. Progress 2026-07-04: ordinary handler names now
      bypass legacy JSON-descriptor parsing unless the first byte is `{`;
      legacy pre-bound descriptors remain supported. A release benchmark over
      500k pointer-handler unpacks measured 43.866ms with failed JSON parsing
      versus 37.898ms with the syntax gate (1.2x faster). The binding-resync
      and instance-key allocation work remains open; a simple `__newindex`
      dirty bit is insufficient because Lua does not invoke it when replacing
      existing globals. Progress 2026-07-04: live `bind:this` proxies now set
      a per-runtime external-access flag only when another component writes
      through the proxy or calls a proxied function. Post-handler neighbor
      resync consumes that flag and skips untouched linked runtimes, while
      touched child-call semantics remain covered by
      `bind_this_event_handler_calls_child_live_and_resyncs_it`. A release
      benchmark over 2k untouched-neighbor checks measured 3.194ms for
      unconditional child resync versus 42.743us for the flag-gated skip
      (74.7x faster).
  - [x] 2026-07-04: plain handler argument unpacking now borrows the handler
        name and event args instead of cloning them into a fresh `String`/`Vec`
        on every dispatch; legacy JSON descriptors and typed pre-bound handler
        args still allocate only when merging is needed. A release benchmark
        over 500k plain handler transfers measured 40.768ms for clone-transfer
        versus 2.548ms for borrowed transfer (16.0x faster).
  - [ ] Instance-key interning remains open. Progress 2026-07-06:
        namespaced handler dispatch now borrows the parsed instance key and
        raw handler name directly from the already-namespaced handler string,
        and clones the component id only on the error/diagnostics path. A
        release benchmark over 500k target resolutions measured 44.668ms for
        clone-heavy resolution versus 10.224ms for borrowed resolution (4.4x
        faster). Full graph-wide instance-key interning remains open.
- [ ] **`bind:this`/live-binding writes mark the whole surface dirty.** Any
      handler that touches state invalidates via `invalidate_script_state()`
      → full template re-eval + tree rebuild (narrow path still rebuilds the
      full tree first — see v1.27 item). The typed state-dependency work
      (v1.18) should extend to handler writes: record which public members a
      template actually binds and skip rebuilds for writes nothing binds to.

### C. Events & service delivery

- [ ] **Per-event mutex churn in the observation gate.**
      `deliver_service_event` (`runtime/service_state.rs:167-184`) calls
      `observes_service_event` on every component per event, which locks that
      component's `runtimes` mutex and queries tracked-field maps
      (`shell_component.rs:261-268`); several tracked-field APIs clone whole
      maps/sets (`tracked_service_fields()`,
      `tracked_fields_for_service()` — `scripting/context/runtime.rs:478-497`).
      Maintain a shell-side subscription index (service → component indices),
      invalidated when a runtime's tracked fields/subscriptions change, so
      event routing is a lookup instead of N mutex acquisitions. Experiment
      2026-07-03: a component-local copied summary refreshed after paint/input
      was rejected and reverted. Its production-faithful single-runtime
      release benchmark improved the event gate only from 2.544ms to 2.221ms
      over 100k calls (1.1x), while refreshes had to clone the tracked maps.
      The shell-side index described above remains the viable design because it
      also eliminates the O(component count) scan rather than merely moving
      locks into refresh work.
- [ ] **Backend providers still exec-poll by default.** `spawn_backend_service`
      drives a tokio interval that re-runs `exec` subprocesses per tick
      (`runtime/backend/src/lib.rs:157-…`). The pipewire item above tracks one
      backend; the generic gap is push-based host API primitives (D-Bus
      signal subscribe, fd/socket watch, `pw-dump --monitor`-style stream
      adoption) so providers can be event-driven and the safety poll becomes
      the fallback, not the mechanism.

### D. Rendering & per-frame work

- [ ] **Fractional HiDPI forces full-surface repaint every frame.** `paint`
      sets `surface_pixels_invalid = true` whenever `scale` is non-integer
      (`shell/component/shell_component.rs:460-462`), so on a 1.25/1.5×
      output _every_ frame is a full clear+repaint+full-damage present —
      partial damage only exists at integer scales. Fix the underlying
      logical-vs-physical damage-clip mismatch (compute/clip damage in
      physical pixels through the painter) so the retained partial path works
      at fractional scale. Likely the single biggest win on fractional-scale
      setups. Experiment 2026-07-03: a physical-damage rect fix was correct
      byte-for-byte against forced-full repaint, but rejected as a performance
      change for now. End-to-end release benchmarks did not show a meaningful
      CPU-side win: one-box 1200×600 forced-full 28.066ms vs partial 28.367ms,
      and large 3600×1800 forced-full 74.918ms vs partial 73.910ms. Revisit
      with compositor/upload damage instrumentation before marking this done.
- [ ] **Per-frame full-tree fingerprinting even when clean.**
      `RetainedWidgetTree::update` re-walks every node, hashes ~50 style
      fields + every attribute/handler string (FNV byte-at-a-time), allocates
      a snapshot (with a `child_ids` Vec) per node into a scratch map, and
      clones snapshots on change (`runtime_tree.rs:98-163,293-392`). The
      v1.27 "generation-aware diff" item covers skipping clean subtrees; add:
      hash with a word-at-a-time hasher (fxhash), reuse snapshot allocations
      in place (index by slotmap key instead of rebuilding the `NodeId` map),
      and stop hashing shell-owned annotation attributes that already have
      typed change tracking (`_mesh_scroll_*`, `_mesh_key`). Partial
      2026-07-03: `RuntimeTreeHasher` now implements primitive `write_*`
      methods so numeric style fields are mixed word-at-a-time instead of
      falling back to byte-at-a-time hashing. A release benchmark over 500k
      style fingerprints measured 118.362ms for the old byte fallback versus
      63.946ms primitive-aware (1.9x faster). Snapshot allocation reuse and
      broader shell-owned annotation filtering remain open. Progress
      2026-07-04: `_mesh_key` is no longer included in the attribute hash
      because the same identity is already encoded by the retained `node.id`;
      structural movement still changes parent `child_ids`. A 10-level-key
      release microbenchmark over 2M fingerprints measured 98.724ms with the
      redundant key hash versus 44.799ms without it (2.2x faster). Scroll and
      other shell annotations remain hashed until they have equivalent typed
      change tracking. Progress 2026-07-13: retained attribute fingerprints now
      skip `_mesh_scroll_*` and `_mesh_content_*` annotations because
      `layout_fingerprint()` already tracks the same resolved typed scroll
      metrics. A standalone Rust benchmark matching the attribute-hash loop
      measured 475.5ms with redundant scroll/content attribute hashing versus
      32.9ms with the typed-annotation skip over 2M hashes (14.5x faster for
      that subpath); in-crate shell verification remains blocked locally by
      the missing `xkbcommon.pc` system dependency. Progress 2026-07-04:
      retained snapshot `child_ids` now
      use inline storage for up to eight children, eliminating the per-node
      heap allocation for normal UI trees while spilling safely for wider
      containers. A 4-child release microbenchmark over 2M snapshots measured
      9.811ms with fresh `Vec` allocation versus 2.810ms inline (3.5x faster).
      The transient retained dirty `SecondaryMap` now also swaps through a
      scratch slot instead of reallocating on each interaction update; a
      128-dirty-node release benchmark over 20k updates measured 6.622ms fresh
      versus 3.419ms reused (1.9x faster). Progress 2026-07-04: retained
      snapshot updates now remove stale nodes before draining the per-frame
      scratch map, then move changed/inserted `RetainedNodeSnapshot`s into
      slotmap storage instead of cloning them. Release benchmark:
      clone-transfer 216.847ms vs drain-move 177.698ms over 5.12M snapshot
      transfers (1.2x faster). Broader clean-subtree skipping and slotmap-keyed
      snapshot reuse remain open. Progress 2026-07-04: pre-bound event handler
      args in retained attribute fingerprints now hash `serde_json::Value`
      structure directly instead of allocating a serialized string for every
      arg. A release benchmark over 500k nested JSON arg fingerprints measured
      433.760ms for `to_string` hashing versus 92.355ms for direct typed
      hashing (4.7x faster). Progress 2026-07-10: `_mesh_focused` is no
      longer included in retained attribute fingerprints because the same
      state change is already tracked by the typed `ElementState` fingerprint.
      Added regression coverage and a release-only benchmark; the local
      dev-shell run measured 82.703ms with redundant hashing versus 58.788ms
      with the skip over 2M fingerprints (1.4x faster).
- [ ] **`WidgetNode` allocation profile.** Every node carries `tag: String`,
      `attributes: BTreeMap<String,String>`, `event_handlers:
    BTreeMap<String,String>` (`ui/elements/src/tree.rs:44-68`), rebuilt
      from the template on every script invalidation and deep-cloned by the
      input path. Interning (v1.23) plus a small-map type (attrs are
      typically <8 entries; `Vec<(Symbol, CompactString)>` beats a BTreeMap)
      and moving shell annotations (`_mesh_key`, scroll offsets, focus flags,
      selection coords — currently formatted floats in string attributes,
      `runtime_tree.rs:729-743`, `rendering.rs:697-728`) to typed fields
      would shrink both build and diff cost. Overlaps v1.23/v1.27; listed
      here because the _authoring_ of new annotations keeps growing the
      string surface.
- [ ] **`finalize_tree` runs ~8 full-tree walks per finalized frame** beyond
      the annotation fuse already tracked (v1.27): `annotate_runtime_tree`,
      `append_class_recursive` (exit/enter classes), `annotate_surface_shortcuts`,
      `annotate_overflow_tree`, `merge_runtime_primitive_defaults`,
      `collapse_promoted_popover_wrappers`, `constrain_error_placeholders`,
      `annotate_selection_tree` (`shell/component/rendering.rs:238-432`).
      Several are only relevant when a feature is active (no popovers → no
      collapse walk; no selection → skip). Gate the conditional walks on
      cheap presence flags and fold the unconditional ones into the fused
      traversal. Partial 2026-07-03: promoted-popover collapse and generated
      error-placeholder constraints are now guarded by component-level presence
      flags set at the actual marker creation sites; normal trees skip both
      marker walks. Surface shortcut annotation now also returns before loading
      keyboard settings when neither manifest nor legacy settings declare
      shortcuts. A release microbenchmark over 20k plain-tree finalizations
      measured 361.497ms for the two old marker walks versus 2.375us for the
      gated path (152k×). The always-needed annotation/restyle/layout walks and
      broader traversal fusion remain open. Rejected experiment 2026-07-04:
      fusing surface and child enter/exit class annotation into one full-tree
      traversal measured 87.249ms versus 52.903ms for the existing targeted
      searches/subtree walks (0.6x). The prototype was reverted; any future
      fusion needs to avoid scanning unrelated branches. Progress 2026-07-04:
      text-selection annotation now resolves the selected `_mesh_key` with the
      existing keyed node lookup and annotates only that node instead of running
      a selection-specific recursive tree walk. Release benchmark on a broad
      tree: recursive 4.072s vs keyed 3.857s over 10k iterations (1.1x faster).
      Progress 2026-07-10: targeted interaction restyle now carries both the
      full affected-descendant set for CSS matching and a root-only set for
      runtime primitive default merging, so hover/focus frames stop applying
      default fills across unrelated subtrees. Added regression coverage and a
      release-only benchmark; the local dev-shell run measured 2.593s for
      full-tree default merge versus 1.923s targeted over 5k synthetic
      interaction updates (1.3x faster). Progress 2026-07-12: the mandatory
      `annotate_runtime_tree` traversal no longer allocates a
      `source_element_tag(node).to_string()` for every node; it borrows the
      source tag only in the choice/select branches that need it. Added a
      release-only benchmark over 20k plain-tree walks; the local dev-shell run
      measured 250.396ms for eager allocation versus 58.000ms for lazy
      borrowed checks (4.3x faster for that annotation subpath). Progress
      2026-07-13: interaction changed-subtree collection now converts changed
      hover/focus runtime paths to stable `NodeId`s once, then matches
      `node.id` during the tree walk instead of probing string key sets for
      every node. A standalone Rust microbenchmark matching the collector shape
      measured 825.6ms for the string-key collector versus 498.4ms for the
      `NodeId` collector over 20k synthetic updates (1.66x faster); in-crate
      shell tests/benchmark remain blocked locally by the missing `xkbcommon.pc`
      system dependency.
- [ ] **Layout + display list**: Taffy tree rebuilt per layout pass and
      display-list subtree flattening per update are already tracked
      (v1.21). Reaffirmed as the dominant structural-frame costs behind
      restyle in this scan; no new sub-findings. Progress 2026-07-04:
      render-object sync now reuses the per-update `dirty_nodes` allocation
      and replaces the separate `visited` hash set with an epoch mark stored on
      each retained render object. Release benchmark: visited set 158.594ms vs
      epoch marks 89.300ms over 20k synthetic updates (1.8x faster). Rejected
      experiment: changing render-object child IDs from `Vec` to `SmallVec`
      measured slower (11.285ms `Vec` vs 21.992ms `SmallVec`) and was reverted.
      Progress 2026-07-10: dirty-ancestor collection for retained display-list
      subtree reuse now stops once all dirty nodes have been found instead of
      always walking the full tree. Added regression coverage for sparse dirty
      ancestor correctness and a release-only benchmark; the local dev-shell
      in-crate run measured 2.334s full-walk versus 5.292ms early-exit over
      the sparse-dirty workload (441.1x faster). Progress 2026-07-10:
      retained display-list
      damage diff now skips the previous-entry removal scan when the new entry
      set has no insertions and the map sizes match, because removals are then
      impossible. Added a release-only benchmark; the local dev-shell in-crate
      run measured 1.905s for the full previous-entry scan versus 185.220us
      for the guarded skip over 200k stable-key updates (10283.4x faster).
- [ ] **CPU Skia raster + SHM is the ceiling.** Painting is skia-safe CPU
      raster into `PixelBuffer` + SHM upload (`render/src/surface/painter/backend.rs`);
      blur/shadows/gradients are CPU per damaged pixel. GPU rendering is
      deferred (v1.25) — when it lands, prefer a `wgpu`/Skia-GPU surface per
      output with the retained display list as the command source, and keep
      SHM as fallback. Until then, the damage-path fixes above (especially
      fractional scale) are the effective lever.
### E. Style system — second-pass findings

- [ ] **Every declaration resolves through a String round-trip.** Theme
      tokens are stored as `TokenValue::Number` but resolution formats them
      (`format!("{n}")`, `resolve.rs:402`) and downstream re-parses
      (`parse_px`, `Color::from_hex` — `resolve.rs:446-461`); `var()`
      resolution walks embedded-reference string substitution per value.
      This is the inner loop of both build and restyle. Extends the v1.23
      typed-declaration item: resolve tokens to typed values
      (`Color`/`f32`/enum) once per theme load and make
      `apply_declaration` consume typed values, keeping strings only for
      diagnostics. Progress 2026-07-06: numeric style resolution now has a
      typed fast path for simple `var(...)`/`prop(...)` references and numeric
      theme tokens, avoiding `TokenValue::Number -> String -> parse_px`
      round-trips for numeric properties while preserving fallback string
      semantics for embedded CSS references. A release benchmark over 500k
      numeric token resolutions measured 83.468ms for the string round trip
      versus 47.757ms for the typed path (1.7x faster). Progress 2026-07-06:
      color style resolution now also has a borrowed fast path for simple
      literals, variables, props, and string theme tokens, avoiding a cloned
      resolved string before `Color::from_hex` when substitution is not needed.
      A release benchmark over 500k color token resolutions measured 44.999ms
      for the string-clone path versus 35.997ms for the borrowed path (1.3x
      faster). Progress 2026-07-06: keyword-style declarations now use the
      same borrowed simple-value fast path for direct comparisons across
      `display`, `position`, visibility, flex/alignment, text, and blend-mode
      properties. A release benchmark over 500k keyword token resolutions
      measured 38.788ms for the string-clone path versus 31.852ms for the
      borrowed path (1.2x faster). Progress 2026-07-06: dimension declarations
      (`width`, `height`, `flex-basis`) now parse borrowed simple values as
      well, avoiding allocation before `parse_dimension` for common tokenized
      sizes. A release benchmark over 500k dimension token resolutions measured
      48.995ms for the string-clone path versus 41.248ms for the borrowed path
      (1.2x faster). Progress 2026-07-06: overflow declarations
      (`overflow`, `overflow-x`, `overflow-y`) now parse borrowed simple
      values too. A release benchmark over 500k overflow token resolutions
      measured 57.668ms for the string-clone path versus 47.218ms for the
      borrowed path (1.2x faster). Progress 2026-07-06: transition/animation
      duration and delay declarations now parse borrowed simple values before
      `parse_first_time_ms`. A release benchmark over 500k time token
      resolutions measured 120.253ms for the string-clone path versus
      113.080ms for the borrowed path (1.1x faster). Progress 2026-07-06:
      `transition-property` now parses borrowed simple property lists before
      `parse_transition_properties`. A release benchmark over 500k transition
      property token resolutions measured 72.124ms for the string-clone path
      versus 65.417ms for the borrowed path (1.1x faster). Progress
      2026-07-06: `filter` and `backdrop-filter` now parse borrowed simple
      values before `parse_filter`. A release benchmark over 500k filter token
      resolutions measured 52.210ms for the string-clone path versus 43.185ms
      for the borrowed path (1.2x faster). Progress 2026-07-06:
      `background-image` now parses borrowed simple values before
      `parse_background_image`. A release benchmark over 500k gradient token
      resolutions measured 71.205ms for the string-clone path versus 62.134ms
      for the borrowed path (1.1x faster). Progress 2026-07-06: edge
      shorthands (`padding`, `margin`, `border-width`, `inset`) now parse
      borrowed simple values before `parse_edges_shorthand`. A release
      benchmark over 500k edge shorthand token resolutions measured 120.785ms
      for the string-clone path versus 112.609ms for the borrowed path (1.1x
      faster). Progress 2026-07-06: `border-radius` shorthand now parses
      borrowed simple values before `parse_corners_shorthand`. A release
      benchmark over 500k corner shorthand token resolutions measured 85.640ms
      for the string-clone path versus 82.162ms for the borrowed path (~4%
      faster). Progress 2026-07-06: `border` and `border-color` now parse
      borrowed simple values before `apply_border_shorthand` /
      `parse_border_color_shorthand`. A release benchmark over 500k border
      shorthand token resolutions measured 111.028ms for the string-clone path
      versus 96.613ms for the borrowed path (1.1x faster). Progress
      2026-07-06: `transform-origin` now parses borrowed simple values before
      `parse_transform_origin`. A release benchmark over 500k transform-origin
      token resolutions measured 137.328ms for the string-clone path versus
      129.423ms for the borrowed path (1.1x faster). Progress 2026-07-06:
      `transform` now parses borrowed simple values before `parse_transform`.
      A release benchmark over 500k transform token resolutions measured
      120.761ms for the string-clone path versus 104.237ms for the borrowed
      path (1.2x faster). Progress 2026-07-06: `box-shadow` now parses
      borrowed simple values before `parse_box_shadow`. A release benchmark
      over 500k box-shadow token resolutions measured 144.953ms for the
      string-clone path versus 130.210ms for the borrowed path (1.1x faster).
      Progress 2026-07-06: `flex` now resolves simple values through the
      borrowed path before applying shorthand semantics. A release benchmark
      over 500k flex token resolutions measured 80.558ms for the string-clone
      path versus 73.508ms for the borrowed path (1.1x faster). Progress
      2026-07-13: `apply_flex_shorthand` now reads the first three whitespace
      fields directly instead of collecting all tokens into a temporary `Vec`.
      A release microbenchmark over 2M flex shorthand parses measured
      150.266ms for `Vec` collect versus 129.296ms for iterator fields (1.2x
      faster for that parser subpath). Progress 2026-07-13:
      `parse_overflow_shorthand` now reads the first two whitespace fields
      directly instead of collecting into a temporary `Vec`. A release
      microbenchmark over 3M overflow shorthand parses measured 81.771ms for
      `Vec` collect versus 61.478ms for iterator fields (1.3x faster for that
      parser subpath). Progress 2026-07-13: `parse_transform_origin` now reads
      the first two whitespace fields directly instead of collecting into a
      temporary `Vec`. A release microbenchmark over 3M transform-origin
      parses measured 93.661ms for `Vec` collect versus 65.960ms for iterator
      fields (1.4x faster for that parser subpath). Progress 2026-07-13:
      animation keyword
      properties (`transition-timing-function`, `animation-name`,
      `animation-timing-function`, `animation-iteration-count`,
      `animation-direction`, `animation-fill-mode`, `animation-play-state`) now
      use the borrowed simple-value resolver before parsing first-list-item
      keywords. A release benchmark over 500k timing-function token
      resolutions measured 29.373ms for the string-clone path versus 25.064ms
      for the borrowed path (1.2x faster).
- [x] **Theme component defaults re-applied per node from string maps.**
      `apply_theme_component_defaults` parses `HashMap<String, String>`
      defaults on every node resolution (already visible in the
      post-2026-06-10 toggle profile note above). Pre-bake per-tag
      `ComputedStyle` prototypes once per theme change and start resolution
      from a memcpy of the prototype instead of re-applying string
      declarations.
  - [x] 2026-07-05: no-diagnostics theme default application now applies
        borrowed property names directly instead of constructing a temporary
        `Declaration` for every default on every node. A release benchmark over
        200k default applications measured 165.045ms for declaration allocation
        versus 154.446ms for direct property application (1.1x faster).
  - [x] 2026-07-09: each `StyleResolver` now pre-bakes and caches the resolved
        `ComputedStyle` plus custom-variable seed per `(module, tag)`, then
        clones that prototype before applying matched rules. Resolver-local
        caches naturally invalidate on theme/prop rebuilds and keep module
        defaults isolated. A release benchmark over 200k cache-hit resolutions
        measured 2.931s reapplying an eight-property string map versus 29.740ms
        from the prototype (~98.5x faster).
### F. Animation & layout per-frame overhead

- [x] **Retained Taffy layout still re-syncs every node's style per pass.**
      `compute_incremental` → `update_retained_node_styles` walks the whole
      tree rebuilding `taffy_style_for_node` and re-populating
      `node_map`/`text_nodes` HashMaps on every layout-dirty frame
      (`ui/elements/src/layout.rs:346-390`), even when one node changed.
      Feed the retained-tree dirty set (already computed in
      `RetainedWidgetTree::update`) into layout so only dirty nodes get
      `set_style` calls — Taffy caches internally, but MESH pays the full
      style-conversion walk. (Structural rebuild case is tracked at v1.21;
      this is the _non-structural_ per-frame cost.) Progress 2026-07-04 for the
      paint-only case: when available geometry and layout dirtiness are both
      unchanged, `compute_incremental` now returns before rebuilding node/text
      maps, converting styles, or calling Taffy `set_style`. A layout-dirty or
      resized frame still synchronizes the full retained tree immediately
      before layout, preserving deferred correctness. The 1,365-node release
      microbenchmark over 2,000 paint-only passes measured 378.430ms for the
      old synchronization walk versus 40.369us for the fast path (9,374x).
      Dirty-node-only synchronization within actual layout passes remains a
      possible follow-up once retained-tree dirty IDs are exposed here.
      Rejected experiment 2026-07-04: retaining and clearing the temporary
      `node_map`/`text_nodes` allocations made the end-to-end layout pass
      slightly slower (77.502ms scratch versus 77.033ms fresh, 0.99x), because
      full style synchronization and map clearing dominate. The prototype was
      reverted. Completed 2026-07-12 with the T-layout closure:
      non-structural layout frames now feed retained layout-relevant dirty
      `NodeId`s into `LayoutEngine::compute_incremental_with_dirty_nodes`, so
      Taffy `set_style`/`mark_dirty` is limited to dirty nodes while structural
      uncertainty still falls back to the full retained sync. `node_map` and
      text measurement context remain populated for all retained nodes because
      they are needed by layout output and measurement callbacks. Verification:
      `cargo test -p mesh-core-elements retained_layout` passes; shell crate
      verification remains blocked by the missing `xkbcommon.pc` system
      dependency.

### G. Lua runtime — state sync & handler overhead

### H. Presentation & memory

- [ ] **Extra full-buffer memcpy per present.** Skia paints into
      `PixelBuffer`, then `copy_bgra_to_canvas`/`copy_bgra_damage_to_canvas`
      memcpys into the SHM mapping (`presentation/src/wayland_surface/backend.rs:514-646`).
      The damage-scoped copy path is good, but full-present frames (first
      paint, resize, fractional scale until fixed) pay paint + full copy.
      Have Skia render directly into the mapped SHM canvas
      (`with_skia_canvas` over the pool slot) for the active buffer,
      keeping `PixelBuffer` only as the retained/compare copy — or adopt
      double-buffered direct paint once damage tracking is per-buffer.
- [ ] **SHM pool thrash on resize.** Any size change clears and re-creates
      all `SHM_BUFFER_POOL_DEPTH` buffers (`backend.rs:251-260`). A
      content-measured surface that animates its size (expanding popover,
      growing launcher list) reallocates the whole buffer set every frame.
      Round buffer allocation up to size classes (e.g. next-64px) and
      present with viewport crop, so gradual resizes reuse allocations.
- [ ] **Startup compiles modules serially.** Module discovery + `.mesh`
      parse + compile runs one directory at a time on the main thread
      (`shell/discovery.rs:126+`). Parse/compile are pure per-module —
      parallelize with rayon/spawn_blocking to cut shell start latency
      (matters for session startup perception vs. quickshell).
      Progress 2026-07-05: `FrontendCatalog::from_modules` now compiles the
      sorted frontend module set with an indexed Rayon pipeline, preserving
      deterministic collection/error order while running independent compile
      work concurrently. A release benchmark over 20 builds of the nine
      shipped frontend modules measured 63.48ms sequential versus 32.70ms
      parallel (~1.9x faster). Directory discovery and manifest parsing remain
      serial.

### I. Composition, display list & proxies — third-pass findings

- [ ] **No component-level render memoization — the strategic gap.** Every
      surface rebuild re-evaluates _every_ embedded/local component's
      template from scratch: `render_import`
      (`shell/component/composition.rs:12-100`) re-clones props into a fresh
      `HashMap<String, serde_json::Value>`, re-`format!`s instance keys,
      re-runs `bind_child_instance`, and re-renders the child subtree even
      when that instance's props and script state are untouched. This is why
      one reactive variable changing anywhere re-costs the whole surface.
      Each `EmbeddedFrontendRuntime` already has a
      `ScriptState::mutation_generation`; cache each instance's built
      subtree keyed by (props fingerprint, state generation, locale/theme
      generation) and reuse it wholesale on rebuild. This is the
      component-granular complement to the v1.27 node-level narrow re-eval
      and probably the single largest structural win for complex surfaces.
      Progress 2026-07-05: embedded/local runtime prop sync now uses a single
      runtime-map lock for existing instances and applies props directly to a
      newly-created runtime after its render hook, instead of inserting and
      looking it up again. A release microbenchmark over 1M existing-instance
      updates measured 26.851ms for `contains_key` + second `get_mut` lock
      versus 12.362ms for one `get_mut` lock (2.2x faster). Full subtree
      memoization remains open. Progress 2026-07-05: prop-bound handler
      matching now scans borrowed event-handler maps and only clones matched
      handler entries instead of cloning each node's full handler map before
      checking for matches. A 65-node no-match release benchmark over 50k
      passes measured 1.089s for clone-then-scan versus 877.216ms for borrowed
      scan (1.2x faster). Full subtree memoization remains open.
- [ ] **Display payload text still clones string attributes.** Display-entry
      comparison and paint-node creation still clone/deep-compare per-entry
      strings (`content`/`value`/`src`/`name`). Consider sharing node text via
      `Arc<str>` between `WidgetNode` and display entries, or introducing a
      compact interned attribute payload, after auditing the `WidgetNode` and
      renderer payload contract. Progress 2026-07-05: display primitive
      signatures now hash paint payload attributes by tag instead of hashing
      text/input/icon/slider attributes for every node. This also avoids
      display-list churn when irrelevant payload-like attributes change on
      generic nodes. A mixed 512-node release benchmark over 20k signature
      passes measured 925.336ms for all-payload-attrs hashing versus
      219.760ms for tag-aware hashing (4.2x faster). Actual string sharing
      remains open. Rejected experiment 2026-07-05: replacing payload-owned
      strings with `Arc<str>` made a two-string input-payload clone slower:
      67.591ms versus 63.400ms for owned `String` clones over 5 million
      iterations (6.6% regression). A useful solution must avoid node-to-payload
      allocation without adding atomic bumps to every command clone.
- [ ] **Storage reads clone per Lua access.** `self.storage.key` reads lock
      the storage mutex and clone the JSON value per access
      (`scripting/storage.rs:275-307`); render hooks that read storage pay
      this per frame. Minor today; becomes visible once handlers use
      storage more. Consider caching the storage table Lua-side and
      invalidating on write. Rejected experiment 2026-07-04: a private
      Lua-table cache for scalar values measured 50.238ms versus 39.202ms for
      the existing lock/clone/convert path (0.8x); the extra Lua lookup cost
      outweighed the saved Rust work, so the prototype was reverted. A future
      attempt should target shared immutable JSON values or lock avoidance
      without adding another Lua table lookup. Progress 2026-07-12:
      `self.storage.snapshot` is now installed as a table-owned Lua function
      once instead of being allocated from `__index` on every method lookup.
      This does not change scalar storage read cloning, but removes repeated
      function allocation for render hooks that call `self.storage:snapshot()`.
      Added coverage that snapshot lookup does not track a storage-key read
      plus a release-only benchmark; the local dev-shell run measured
      602.437ms for per-lookup function creation versus 548.181ms for the
      table-owned method over 100k snapshot calls (1.1x faster).
### J. Algorithmic complexity — quadratic hot-path patterns (fourth pass)

Targeted scan for accidentally-super-linear loops. These compound with each
other: an uncoalesced motion event multiplied by an O(depth × n) hover dispatch
multiplied by O(n) tree clones is where interaction latency actually goes.

- [ ] **Runtime key paths make deep trees O(n × depth).** Every node's key
      is the full slash-joined ancestor path built with
      `format!("{key}/{index}")` and FNV-hashed from scratch per node per
      frame (`runtime_tree.rs:616-622,281-291`) — a 10-deep list row hashes
      ~40-byte strings for every row every frame, and key length grows with
      depth. Derive ids by hash-chaining `(parent_id, child_index)` — O(1)
      per node, no string at all — and keep the string path only for debug
      builds / diagnostics. Progress 2026-07-04: runtime node IDs now hash-chain
      `(parent_id, child_index)` instead of rehashing each full ancestor path.
      IDs remain deterministic, nonzero, and sibling-distinct. A 10-level
      release microbenchmark over 500k iterations measured 36.394ms for full
      path hashing versus 5.755ms for parent chaining (6.3x faster). String
      paths are still built because interaction state and refs currently use
      them as public runtime keys; removing those allocations remains open.
      Progress 2026-07-10: runtime annotation now builds those public key
      paths with one mutable string buffer instead of allocating a formatted
      child key at every edge. Added key-string regression coverage and a
      release-only benchmark; the local dev-shell run measured 1.091s for
      `format!("{key}/{index}")` versus 421.848ms for append/truncate over
      20k broad-tree iterations (2.6x faster). Progress 2026-07-13: scroll
      overflow annotation now uses the same append/truncate path strategy and
      avoids cloning existing scroll-offset keys during steady-state lookups.
      A release benchmark over 20k broad-tree annotation passes measured
      988.379ms for recursive formatted child keys versus 710.105ms for the
      path buffer (1.4x faster).
- [ ] **`finalize_tree` closing-popover pass: O(closing-keys × tree)**
      `find_node_by_key_mut` per closing key (`rendering.rs:273-279`).
      Trivial count in practice; fold into the fused annotation walk (D)
      rather than fixing separately. Rejected experiment 2026-07-05: replacing
      the per-key searches with one full-tree inherited-state traversal was
      slower for the realistic small-key case (855.098ms existing per-key
      search vs 1.035s one-walk over 2k broad-tree iterations), so the
      prototype was reverted.
- [ ] **Slider drag worst case = every quadratic above at once.** Each
      uncoalesced motion during a drag runs slider-value tree walks ×3, a
      handler call (Lua + full `sync_state_from_lua`), then
      `invalidate_script_state()` → full template rebuild + restyle + layout + paint (`input/mod.rs:163-186`). With motion coalescing (above) plus
      routing slider drags through the STATE/interaction-restyle path
      instead of SCRIPT invalidation (the knob position is
      shell-owned state — `slider_values` — not script state), a drag frame
      should cost a targeted restyle, not a rebuild.
      Progress 2026-07-10: handlerless slider press/move frames now invalidate
      through interaction restyle instead of unconditional script rebuild,
      while sliders with `change`/`release` handlers preserve the script
      invalidation path so reactive labels still update. Added policy tests for
      both paths and a release-only repaint benchmark; the local dev-shell run
      measured 790.919ms for forced script rebuild versus 213.822ms retained
      interaction repaint over 200 handlerless drag frames (3.7x faster).

### K. Threading & repaint suppression (fifth pass)

MESH is effectively single-threaded for all UI work: script execution, tree
build, restyle, layout, Skia raster, and present for **every surface** run
serially inside `Shell::run` on the main thread (`shell/runtime/mod.rs:173+`).
The Tokio runtime (`runtime/mod.rs:182`) only hosts backend pollers and IPC.
QtQuick's render loop, by contrast, splits scene-graph sync from rendering.
The Lua VMs are `!Send` and must stay on the shell thread — but everything
after the display list is built does not.

- [ ] **Parallelize paint across surfaces.** After `finalize_tree`, painting
      is pure: display list + `PixelBuffer` in, pixels out. Surfaces are
      independent (own buffer, own damage). Restructure `render_components`
      into two phases — phase 1 (serial, VM-bound): script hooks, build,
      restyle, layout, display-list update per dirty surface; phase 2
      (parallel): `paint_pixel_regions` + SHM copy per surface via rayon
      scope. The painter's text/glyph/gradient caches are already
      `thread_local` (`painter/backend.rs:29`, `text.rs:28-48`), so worker
      threads get their own — verify cache hit rates don't crater with a
      pinned worker-per-surface mapping. Bar + popover + launcher painting
      concurrently roughly divides paint latency by the surface count.
- [ ] **Pipeline paint against the next frame's script work.** Even with one
      surface, phase 2 for frame N can overlap phase 1 of frame N+1 (double-
      buffer the `PixelBuffer`, hand the display list snapshot to a render
      thread, present from there). This is the classic guarded-render-loop
      design; it halves effective frame latency for rebuild-heavy frames.
      Bigger lift than per-surface parallelism — do that first.
- [ ] **Tile-parallel raster for large damage.** Within one buffer, split
      full-surface repaints (theme change, first paint, launcher open) into
      horizontal bands painted in parallel (disjoint `&mut [u8]` slices via
      `split_at_mut`; each band gets its own Skia canvas with a band clip).
      Only worth it above a damage-area threshold; measure with the v1.21
      profiles first.
- [ ] **Move blocking file IO off the shell thread.** `load_graph_i18n_catalogs`
      does `fs::read_to_string` per catalog on mount (`component/runtime.rs:136-171`),
      settings/theme reloads re-read files inline in the loop, and icon/SVG
      cache _misses_ rasterize on the paint path. Route one-shot IO through
      `spawn_blocking` with a completion event (the loop already wakes on
      eventfd), and make icon-cache misses paint a placeholder frame and
      fill in on the next wake instead of stalling the frame.
### L. Live performance debugging — design

Goal: see hotspots _live_ while interacting with the shell, with cause
attribution (which rule, which component, which invalidation), without the
measurement tool perturbing what it measures. Builds on what already exists:
`ProfilingStage` accumulators + `ProfilingSnapshot` (`runtime/profiling.rs`),
`ProfilingInvalidationSnapshot` (per-paint rebuild/retained/narrow/damage
counts), the `DebugOverlay` painter, `mesh.debug.*` IPC, and the
debug-inspector's profiling start/stop. Tiered by effort:

- [ ] **Tier 1 — in-shell perf HUD painted by the renderer, not a module.**
      A HUD that is itself a `.mesh` surface would pollute the numbers with
      its own rebuild/restyle cycle at every update. Instead extend the
      existing `DebugOverlay` (which already paints layout bounds directly
      into the buffer post-paint, `frontend/render/src/surface/debug_overlay.rs`)
      with a profiling mode, toggled by the existing `CoreRequest` debug
      path: - **frame waterfall strip**: last ~120 frames as stacked bars (script /
      build / restyle / layout / display-list / paint / SHM / present),
      color-coded, 16.6 ms budget line — the data is already in
      `ProfilingSurfaceSnapshot.recent_samples`, it just needs a ring
      buffer keyed by frame rather than by stage; - **live counters**: FPS, presents vs skipped, damage area % of
      surface, retained-path vs full-rebuild ratio, narrow-path hits — all
      already in `ProfilingInvalidationSnapshot`, currently only visible in
      the inspector module; - **paint flashing** (the Chrome/KWin repaint debugger): translucent
      colored overlay on each frame's damage rects, decaying over ~300 ms.
      This makes "we repainted the whole bar for a clock tick" _visible_
      instantly, and is the single best tool for the repaint-suppression
      work in K. Trivial to add: the damage rects are already in
      `last_present_damage_rects` when the overlay paints.
      HUD paint cost must be excluded from the recorded stages (paint it
      after `PaintTraversal` is recorded) and its damage must not feed back
      into the damage stats (flag its rects).
- [ ] **Tier 2 — cause attribution (top-N tables).** Stages say _what phase_
      is slow; attribution says _why_: - per-style-rule cumulative restyle time + match count (time
      `apply_declaration` per rule id in the cached index; report top 10
      selectors); - per-component-instance build time (wrap `render_import`/embedded
      instance eval — directly measures the memoization win in I); - per-node paint time bucketed by command kind (text/shadow/blur/
      gradient/icon) — the painter already returns `PaintMetrics` with
      shaping/raster micros, extend to per-kind totals; - wasted-work counters: rebuilds whose retained diff was empty,
      restyles with zero changed styles, service deliveries whose payload
      was identical (K), motion events coalesced vs dispatched (J).
      Surface these in the HUD's second page and in the IPC snapshot.
- [ ] **Tier 3 — streaming + offline analysis.** - `mesh.debug.profiling_stream`: push per-frame profiling records over
      the existing IPC bus so an external `mesh-tools-cli perf top`
      TUI can show live tables without any in-shell UI (and without the
      HUD's paint cost); - Chrome-trace/Perfetto JSON export of a captured window (the
      `ProfilingSample` ring buffers already hold timestamps+durations) for
      offline flamegraph comparison before/after each A–K fix; - wire the existing `DebugBenchmarkSnapshot`/`BenchmarkScenarioSnapshot`
      types to the canonical-workload profiles item (v1.21): scripted
      scenarios (idle 10 s, pointer sweep, slider drag, popover open/close,
      theme switch) that run headless and emit a JSON summary — this is the
      regression harness that keeps the wins from A–K from rotting.
      Compare runs in CI against a stored baseline with a tolerance band.

### M. Component composition & template evaluation — 2026-07-04 deep dive

Focused trace of compile → `build_tree_with_state` → `build_widget_node` →
`FrontendCompositionResolver::render_import` → finalize (see
`PERFORMANCE_SECTIONS.md` §1 for the section map). New findings not covered by
passes A–L; `file:line` as of this scan.

Performance:

- [x] **Full layout per embedded instance per rebuild.** `build_tree_with_state`
      always ends with `LayoutEngine::compute_with_measurer`
      (`frontend/compiler/src/lib.rs:203`) and `render_embedded_instance` calls
      it per embedded module instance mid-build; `finalize_tree` then re-lays-out
      the whole tree (`shell/component/rendering.rs:460`). Embedded subtrees get
      ≥3 layout passes per rebuild (+1 per nesting level). Verify nothing reads
      `node.layout` between build and finalize, then skip the build-time layout
      for `FrontendRenderMode::Embedded` (and likely the surface build too).
      Progress 2026-07-09: embedded builds now defer layout until the composed
      surface finalization pass; standalone surface/preview builds retain their
      existing eager layout contract. Added regression coverage for both modes
      and a release-only benchmark: a 513-node embedded tree over 200 builds
      measured 2.757s with eager layout versus 2.447s deferred (~1.13x faster).
- [x] **`{#for}` deep-clones the whole items array every rebuild.**
      `store.get(&for_node.iterable)` (`frontend/compiler/src/render.rs:429`)
      uses owned `get` although borrowed `get_ref` exists and is already used by
      `eval_path`. Switch to `get_ref`; trivial diff. Completed 2026-07-06:
      `{#for}` now borrows iterable arrays through `VariableStore::get_ref`
      when available, keeps an owned fallback for stores that only implement
      `get`, and stores loop items by reference in `LayeredStore`. Added
      regression coverage for the no-owned-root-clone path plus fallback
      coverage for owned-only stores. Release-only benchmark on a clone-heavy
      1k-item array showed borrowed iteration ~1.2x faster locally
      (5.12s -> 4.25s for 80 rebuilds); a small-payload full-render benchmark
      was layout/tree-build dominated and did not show a win, so this is
      specifically an allocation/clone-heavy iterable improvement.
- [x] **Post-hoc full-subtree walks per embedded instance.**
      `namespace_event_handlers` re-`format!`s every handler string on every
      rebuild (`ui/interaction/src/hit_test.rs:359`) even though
      `build_widget_node` already receives `instance_key` — namespace during
      `parse_attributes` instead and the walk disappears.
      `apply_prop_handler_calls` clones each node's whole `event_handlers` map
      and does an O(handlers × props) scan per node
      (`shell/component/composition.rs:213-239`).
      Progress 2026-07-09: imported and local embedded component handlers are
      now namespaced during attribute construction, removing both recursive
      post-build walks while preserving generic preview builds and prop-handler
      linkage. A 512-handler release benchmark over 2,000 rebuild-shaped tree
      clones measured 792.876ms with the post-build walk versus 697.654ms with
      inline namespacing (~1.14x faster). The `apply_prop_handler_calls`
      matching pass now builds one handler-value index per embedded subtree
      instead of repeating an O(handlers × props) scan at every node, while
      preserving first-prop-wins behavior for duplicate bindings. With 16
      handler props and 64 child nodes, 20k release iterations measured
      942.132ms repeated scan versus 524.108ms indexed (~1.8x faster). The
      dominant single-prop case bypasses hash-index construction and compares
      against one resolved handler directly; 50k release iterations over 64
      children measured 1.238s repeated map scans versus 1.159s specialized
      (~1.07x faster).
- [ ] **Per-rebuild prop churn.** `ensure_runtime`/`ensure_local_component_runtime`
      re-`set` every prop into script state per instance per rebuild with 2–3
      runtimes-mutex acquisitions (`shell/component/runtime.rs:408-415`);
      `render_import` rebuilds `props_json` maps and `format!`s instance keys per
      frame (`composition.rs:25-38,90-98`); host+component style-rule slices are
      re-cloned into a merged `Vec` per instance per rebuild
      (`render.rs:266-278`) — cacheable per (host, alias). Progress
      2026-07-06: local-component rendering now threads the already-resolved
      `ComponentFile` and host style-rule slice from `render_import` into
      `render_local_component`/`ensure_local_component_runtime`, removing the
      duplicate host-module and local-component catalog lookups from each local
      component rebuild. Prop map construction, prop state writes, and style-rule
      merge caching remain open. Progress 2026-07-09: embedded and local
      component prop synchronization now skips unchanged public-member writes,
      avoiding JSON-to-Lua conversion, `_ENV` mutation, and module-object
      rebuilding on steady-state parent rebuilds. A release benchmark over
      100k unchanged structured prop writes measured 119.964ms eager versus
      12.451ms equality-gated (~9.6x faster). Prop map construction and
      style-rule merge caching remain open. Progress 2026-07-09: CSS prop
      projection now borrows the runtime's `props` object and only falls back
      to an owned lookup for non-lending stores/live proxies, avoiding a deep
      clone of unrelated instance props per component build. With one declared
      prop in a 129-entry structured props object, 10k release projections
      measured 208.842ms owned versus 1.485ms borrowed (~140.6x faster).
      Progress 2026-07-10: imported/local component prop-map construction now
      uses a shared helper that pre-counts public props and allocates the
      runtime `HashMap` at the right capacity while consistently filtering
      internal binding channels. A release benchmark over 100k rebuild-shaped
      64-prop maps measured 591.288ms for filtered `collect` versus 429.191ms
      for the pre-sized helper (1.4x faster). Prop state writes and style-rule
      merge caching remain open.
- [ ] **Per-node build allocations.** `attach_module_id` inserts a fresh
      `_mesh_module_id` String on every node; `TrackingVariableStore` pushes two
      fresh Strings per dotted read per node; `resolve_event_handler_value` does
      an owned `store.get` per handler attribute. Folds into v1.23 interning but
      listed because composition keeps adding string attributes.
      Progress 2026-07-09: event-handler resolution now prefers
      `VariableStore::get_ref` and falls back to owned `get` only for stores
      that cannot lend a value (such as live proxies). A release benchmark over
      1M handler lookups measured 16.593ms with owned JSON cloning versus
      8.630ms borrowed (~1.9x faster). Consecutive duplicate service-field
      reads within one node are now coalesced before allocating service/field
      strings; 1M repeated reads measured 93.496ms eager versus 11.050ms
      coalesced (~8.5x faster). Progress 2026-07-09: non-consecutive duplicate
      service-field reads within one node are also coalesced before allocation,
      so interleaved expressions like `audio.percent`, `network.ssid`,
      `audio.percent` publish two dependencies instead of three. A release
      benchmark over 250k node-shaped read batches measured 22.424ms
      consecutive-only versus 21.995ms duplicate-scan (~1.0x faster) while
      reducing dependency entries from 1,000,000 to 750,000. Progress
      2026-07-12: `WidgetNode` now carries a typed `module_id` field with
      legacy `_mesh_module_id` attribute fallback, and frontend build/style
      resolution paths use the typed field for normal trees. This removes the
      fresh `_mesh_module_id` attribute insertion per built node while
      preserving hand-built test/tooling compatibility. A release benchmark
      over 500k build-shaped node clones with existing attributes measured
      152.730ms for attribute-map insertion versus 141.105ms for typed-field
      assignment (1.1x faster), before downstream savings from the smaller
      attribute map. Unique tracked-read string allocations remain open.

Structure / correctness:

- [ ] **`and`/`or` template expressions diverge from Lua semantics.**
      `eval_compiled` returns literal `"true"`/`"false"` for `And`/`Or`
      (`frontend/compiler/src/expr.rs:193-204`) instead of the operand values —
      `{name or "Anonymous"}` renders `true`/`false`; only the exact
      `cond and a or b` ternary shape is special-cased to work. Also
      `is_truthy` treats `"0"`/`""` as falsy (Lua does not), and
      `a or b and c` parses with inverted precedence (`and` split before `or`).
      Fix as part of the typed expression-value enum (section A, "stringly-typed
      template expression values") — that item is now correctness work, not just
      an optimization. Doc example using unsupported C-style `?:` fixed in
      `docs/frontend/mesh-syntax.md` 2026-07-04.
- [ ] **Build is not a pure function — prerequisite for render memoization.**
      `render_import` mutates shell state during build via RefCells
      (`pending_surface_states`, `portal_hidden_bindings`,
      `has_promoted_popover_wrappers`, live `bind:this` installation —
      `composition.rs:74-131`). Component-level memoization (section I) would
      silently skip these side effects when serving a cached subtree; make them
      explicit build outputs (a `BuildEffects` struct the caller applies) first.
- [ ] **Typed handler-call linkage matches by value equality.**
      `apply_prop_handler_calls` maps typed args onto child handlers by
      comparing resolved handler *values* to prop values
      (`composition.rs:221-235`); two props bound to the same handler name get
      the wrong args. Link by prop name through the child build instead.
- [x] **Remove the legacy JSON handler-descriptor path.** `unpack_handler_args`
      still parses `{"h":…,"a":…}` strings (`shell/component/runtime.rs:644-664`)
      after typed `EventHandlerCall` landed (section G). Per the
      no-backward-compat project rule, verify nothing produces them and delete.
      Completed 2026-07-06: verified the compiler/shell emit typed
      `EventHandlerCall`s and removed JSON descriptor parsing from dispatch;
      `unpack_handler_args` now always borrows the handler name and event args.
      Release benchmark over 200,000 pre-bound calls measured 95.353ms for the
      old JSON descriptor unpack versus 27.112ms for typed handler-call args
      (3.5x faster).
- [ ] **`{#if}`/`{#for}` always wrap children in a synthetic `column` node**
      (`render.rs:394,423`) — one extra node per conditional/loop paying layout,
      style, hash, and paint, and it forces column flow inside row parents.
      Needs a fragment/transparent-container concept.
- [ ] **No keyed list diffing.** `{#for}` identity is positional (`_mesh_key`
      paths), so any reorder/insert re-styles and re-hashes every following row.
      Add a `key=` attribute; pairs naturally with component memoization
      (section I) and the retained-tree diff work (v1.27).
- [ ] **Magic-string protocol at the composition boundary.**
      `__mesh_embed__::`, `__mesh_binding_*`, `__mesh_bind_this`,
      `_mesh_module_id`, the promoted-popover marker — stringly-typed channels
      between compiler and shell causing prefix parsing and false attribute
      dirtiness. The composition-boundary instance of v1.23 typed fields.
- [x] **Verify dynamic `class="{expr}"` bindings participate in build-time style
      resolution.** Completed 2026-07-09: build-time style matching now derives
      selector class/id identity from resolved dynamic attributes before calling
      `resolve_node_style_for_module_indexed`, so dynamic class styles are correct
      in the initial tree instead of depending on a corrective finalize restyle.
      Added `dynamic_class_participates_in_initial_style_resolution`.
- [x] Minor: `render_import`'s local-component branch does its catalog lookups
      twice (gate in `composition.rs:22-23`, again inside
      `render_local_component`, `runtime.rs:435-440`). Completed 2026-07-10:
      the local branch now threads the already-resolved `ComponentFile`,
      host manifest, and host style-rule slice into `render_local_component`,
      so the duplicate catalog lookup path is gone.

### N. Retained tree, render objects & display list — 2026-07-04 deep dive

Focused trace of annotate → `RetainedWidgetTree::update` → `RenderObjectTree`
→ `RetainedDisplayList` → damage (see `PERFORMANCE_SECTIONS.md` §2). New
findings beyond the D/I/J items; `file:line` as of this scan.

Performance:

- [x] **`ordered_entries` is built per display-list rebuild but consumed only in
      debug builds.** `collect_display_entries` pushes every `(key, entry)` pair
      into a Vec (`render/src/display_list.rs:770-774`) whose sole consumer is
      `compute_batch_metrics` behind `#[cfg(debug_assertions)]`
      (`display_list.rs:891-894`). Release builds pay a full per-entry Vec push
      every rebuild frame for nothing. Gate the collection itself (pass
      `Option<&mut Vec<_>>` or a debug-only sink). Free win.
      Completed 2026-07-05: release builds now compile out the ordered-entry
      scratch buffer and pass no debug sink during entry collection. Two
      release runs over 9.842 million collected entries measured 2.943s versus
      2.881s and 2.941s versus 2.930s (0.4-2.1% faster), with identical damage
      map entry counts.
- [x] **`RenderObjectTree` allocates per node per dirty frame.** `text_slot`
      clones the text `content` String (`render/src/render_object.rs:307`),
      `accessibility_slot` clones the label, `child_id_slot` allocates a fresh
      `Vec<NodeId>` per node (`render_object.rs:263-271`; the retained tree
      already uses an inline `SmallVec` for the same data), `geometry_slot`
      string-parses six `_mesh_scroll_*`/`_mesh_content_*` attributes per node
      (`render_object.rs:296-301`), and `update_inner` allocates two fresh
      `HashSet`s per update (`render_object.rs:97-98`) instead of scratch-reuse.
      This file predates the D-item optimizations and never got them.
      Progress 2026-07-05: geometry now consumes typed scroll metrics (34.5x
      faster than six string parses), dirty-node storage is scratch-reused, and
      text content, accessibility labels, and custom roles reuse retained
      `Arc<str>` allocations when unchanged. The retained-string benchmark
      measured 35.148ms for `String` clones versus 15.648ms for retained arcs
      over 5 million values (2.2x faster). An eight-entry `SmallVec` child-id
      experiment was rejected because it regressed the measured six-child case
      from 28.448ms to 37.879ms. Reusing the retained `Vec` allocation instead
      measured 54.663ms for fresh vectors versus 13.167ms for clear/refill over
      5 million six-child updates (4.2x faster), while preserving arbitrary
      child counts and reorder detection. All listed allocation sources are now
      addressed.
- [ ] **Triple full-tree fingerprinting on every dirty frame.** Three parallel
      diff systems each walk the whole tree and hash/compare overlapping data:
      `RetainedWidgetTree` snapshots (layout/style/attrs/children/state,
      `runtime_tree.rs:102-170`), `RenderObjectTree` paint-data slots
      (transform/clip/geometry/material/primitive/text, `render_object.rs:90-124`),
      and `RetainedDisplayList` per-(node, slot) entry signatures — which
      `collect_display_entries` recomputes for **every** node on any dirty frame
      (`display_list.rs:1384-1433`) even when the dirty set names one node.
      The retained-tree generation gates the clean-frame case only. Unify:
      make `RetainedWidgetTree` the single fingerprint pass and have the render
      object tree and display entries consume its per-node dirty flags,
      re-signing entries only inside dirty subtrees (plus scrolled/moved
      ancestors). This is the §2 complement of the v1.27 generation-aware diff.
      Progress 2026-07-05: display-list batch signatures now hash only the
      material fields relevant to each primitive slot, and entries that already
      carry a batch barrier skip batch-signature hashing entirely because the
      metric never compares them. A 512-node release benchmark over 50k
      background-slot signature passes measured 804.926ms for the previous broad
      material hash versus 69.806ms for the slot-aware hash (11.5x faster).
- [x] **Reused paint subtrees are cloned twice per clean node.**
      `build_paint_subtree`'s reuse path does `previous.clone()` then
      `next_subtrees.insert(id, reused.clone())`
      (`display_list.rs:1488-1491`) — Arc bumps plus span/kind vec copies for
      every clean node on every incremental rebuild. Insert once and return a
      cheap handle/index instead.
      Completed 2026-07-05: retained subtree maps now own whole-subtree `Arc`
      handles, so clean-node reuse clones one handle rather than cloning each
      shared command/kind/order field plus metadata. A release benchmark over
      10 million reuse clones measured 180.455ms fieldwise versus 28.002ms for
      the whole-subtree handle (6.4x faster).
- [x] **Two more full passes per display-list rebuild.**
      `build_command_spans(root, &subtrees)` walks the tree and
      `count_effect_overflow_commands` scans all commands
      (`display_list.rs:895-896`) on every rebuild; both derivable
      incrementally from the subtree reuse bookkeeping.
      Progress 2026-07-05: effect-overflow counts are now accumulated while
      building each retained subtree, composed from cached child counts, and
      reused directly on unchanged generations. A release benchmark over
      20,000 metric queries with nonzero effects measured 746.477ms for the
      former command scan versus 9.499us for retained reads, with identical
      totals. Command spans are now composed as subtree-relative metadata and
      exposed from the root through a shared handle, preserving exact span
      ordering while removing the second tree walk. A release benchmark over
      10,000 assemblies measured 608.869ms for traversal versus 36.806us for
      retained root handles, with identical 25.21 million aggregate spans.
- [x] **Scroll state round-trips float→string→float three times per node per
      frame.** Written as `"{:.2}"` strings in `annotate_runtime_tree`
      (`runtime_tree.rs:819-832`), re-parsed in `collect_display_entries`
      (`display_list.rs:1417-1426`), `build_paint_node` scrollbars (six
      `attr_f32` calls), and `geometry_slot` (six more). Also quantizes offsets
      to hundredths. The concrete §2 instance of the v1.23/v1.27 typed
      `WidgetNode` fields item.
      Completed 2026-07-05: `WidgetNode` now carries optional typed scroll
      metrics used by runtime annotation, overflow measurement, retained-tree
      invalidation, hit testing, render objects, display-list construction, and
      both painters. Legacy attributes remain a fallback for hand-built nodes.
      A release geometry benchmark over 2 million snapshots measured 186.504ms
      for six string parses versus 5.407ms for typed fields (34.5x faster), and
      offsets are no longer quantized to hundredths.
- [x] **Handler-call args re-serialize to JSON strings per fingerprint.**
      `attributes_fingerprint` does `arg.to_string()` per pre-bound arg per
      node per frame (`runtime_tree.rs:479`). Hash the `serde_json::Value`
      structurally instead.
      Completed 2026-07-05: typed handler arguments are hashed recursively by
      JSON variant and primitive value without allocating serialized strings.
      The release benchmark measured 415.585ms for `to_string` hashing versus
      94.309ms for structural hashing (4.4x faster).

Structure:

- [x] **The primitive-aware hasher improvement never reached the render crate.**
      `RuntimeTreeHasher` got word-at-a-time `write_*` methods (D, 1.9x), but
      `DisplaySignatureHasher` (`display_list.rs:1305-1325`) and
      `RenderObjectHasher` (`render_object.rs:51-70`) are still byte-at-a-time
      FNV copies. Either port the primitive methods or — better — share one
      hasher type; three hand-rolled FNV implementations is the maintenance
      smell that let this drift.
      Completed 2026-07-05: both render hashers now mix primitive values in one
      operation while preserving byte-wise hashing for strings and slices. A
      release benchmark over a representative primitive field mix measured
      3.072ms for the byte fallback versus 2.232ms word-at-a-time (1.4x
      faster across 5 million iterations).
- [x] **No `NodeId` collision detection.** Runtime ids are FNV/chained hashes
      of key paths (`runtime_tree.rs:346-365`) used as identity keys by all
      three retained systems and the display-list keys; a collision silently
      aliases two nodes (wrong reuse, wrong damage) with no diagnostic. Add a
      debug-build assertion where `node_keys` is populated.
      Completed 2026-07-09: retained snapshot collection now asserts in debug
      builds when two nodes produce the same `NodeId`, with regression coverage
      for duplicate-id detection. Release builds keep the previous zero-cost
      insert path.
- [x] **Identity travels as a string attribute.** `annotate_runtime_tree`
      writes `_mesh_key` into `attributes` (`runtime_tree.rs:711`) purely so
      interaction/refs/metrics can read identity back out of a string map,
      which in turn forced the `_mesh_key` hash-exclusion special case in
      `attributes_fingerprint`. Typed field on `WidgetNode` (v1.23) retires
      both.
      Completed 2026-07-12: `WidgetNode` now carries a typed `mesh_key`
      field with legacy `_mesh_key` attribute fallback for hand-built tests and
      tooling. Runtime annotation writes only the typed field, retained-tree
      fingerprints no longer special-case `_mesh_key`, and interaction,
      layout, style, animation, metrics/ref publication, keybind, widget
      navigation, and child-surface request paths read identity through
      `WidgetNode::mesh_key()`. A release microbenchmark over 500k assignments
      measured 48.154ms for `_mesh_key` BTreeMap insertion versus 37.245ms for
      typed field assignment (1.3x faster), before counting the downstream
      fingerprint/map-scan savings from the smaller attribute map.
- [ ] Minor: display-list `update_inner` is ~220 lines mixing diff, damage,
      and a ~30-field metrics struct assembly (`display_list.rs:742-961`);
      split when next touched.

### N addendum — 2026-07-04 second pass (display-list subtree internals)

- [ ] **Every rebuilt ancestor copies its entire descendant command list.**
      `PaintSubtreeBuilder::append_child` does
      `extend_from_slice(&child_subtree.commands)`
      (`display_list.rs:586-600`), so each ancestor's flat buffer holds copies
      of all descendant `DisplayPaintCommand`s, and `next_subtrees` retains a
      full flattened copy per node — O(n × depth) command storage and re-copy
      on every ancestor rebuild. This is the retained-memory face of the v1.21
      segment/rope item; fixing v1.21 should make per-node subtrees hold spans
      into shared storage, not owned flattened copies.
- [ ] **A dirty node rebuilds its entire subtree's paint segments.**
      `build_paint_subtree` passes `force_rebuild || node_is_dirty` down to all
      children (`display_list.rs:1563`), so a style-only change on a container
      (hover background) rebuilds every descendant's commands even though
      their geometry and content are unchanged. Only the dirty node's own
      commands need rebuilding when its layout/scroll/clip didn't change;
      children could be re-appended from the previous subtree. Progress
      2026-07-10: paint-only dirty parents now allow clean descendants to
      reuse retained subtrees, while layout/clip/transform/reorder dirty
      parents still force descendant rebuilds. Added regression coverage for
      both paths and a release-only benchmark; the local dev-shell run measured
      564.325ms for forced descendant rebuilds versus 226.123ms with clean
      descendant reuse over 1k paint-only dirty-parent rebuilds (2.5x faster),
      with rebuilt commands dropping from 514k to 2k.
- [x] **`DisplayPaintCommand` embeds a full cloned `DisplayPaintNode` per
      command.** `paint_node.clone()` per Node command
      (`display_list.rs:1524`), with the same node reused for the Scrollbars
      command — each clone copies text/placeholder Strings and the style
      block. Share via `Arc<DisplayPaintNode>` per node with per-command kind.
      Progress 2026-07-12: `DisplayPaintCommand` now shares
      `Arc<DisplayPaintNode>` handles, so node and scrollbar commands for the
      same widget reuse one paint-node payload and retained command-buffer
      clones copy an Arc handle instead of text/style payloads. The in-crate
      release benchmark is present, but this environment cannot link Skia test
      binaries because `freetype`/`fontconfig` are missing; a standalone
      release benchmark over 4M two-command clones measured 548.859ms for
      owned node clones versus 83.270ms for Arc-backed commands (6.6x faster).

### O. Style system & theming — 2026-07-04 deep dive

Focused trace of CSS parse → `StyleRuleIndex` → `StyleResolver` →
`ComputedStyle` (build, restyle, and diagnostics paths) plus theme defaults.
See `PERFORMANCE_SECTIONS.md` §3. `file:line` as of this scan.

Performance:

- [x] **Hidden second full restyle with per-node index construction on every
      rebuild frame.** `record_runtime_style_diagnostics` runs whenever a
      diagnostics sink is attached — which is always in production
      (`shell_component.rs:60`) — on every `"rebuild"`-trigger finalize
      (`rendering.rs:429-431`). It walks the whole tree re-resolving every
      node through the diagnostics path, which builds `StyleRuleIndex::new(rules)`
      **per node** (`resolve.rs:546`) — the exact O(nodes × rules) pattern the
      E-item fixed on the build path — plus a fresh `Vec<String>` classes clone
      and a fresh variables HashMap per node (`rendering.rs:584-590`,
      `resolve.rs:614`). Rebuild frames are the most common invalidation class
      (every service update / handler write). Fix in stages: thread the cached
      index through the diagnostics path; gate the pass on (rules generation,
      tree-structure generation) instead of every rebuild; long-term validate
      declarations once per rule at compile time and delete the runtime pass.
      Completed first stage 2026-07-06: added an indexed diagnostics resolver
      and threaded the existing cached `StyleRuleIndex` through the shell
      runtime style diagnostics walk, removing per-node index construction on
      rebuild diagnostics. Added parity coverage for indexed vs uncached
      diagnostics. Release-only microbenchmark showed cached-index diagnostics
      ~2.4x faster locally (652.3ms -> 270.3ms for 20k diagnostic resolutions
      over 80 rules). Remaining follow-up: gate diagnostics by rules/tree
      generation or move unsupported CSS validation fully static.
- [x] **Per-declaration static validation re-runs per node per pass.**
      `apply_declaration_no_diagnostics` runs `style_profile_status`,
      `is_supported_css_property`, `contains_deprecated_token_reference` (a
      string scan of the value), and `is_strict_animation_property` for every
      declaration of every matched rule on every node on every restyle
      (`resolve.rs:916-950`). All are pure functions of the declaration;
      precompute them once per rule into a validated/compiled declaration at
      rule-build time. Cheap first step toward the v1.23 typed-declarations
      item. Progress 2026-07-12: diagnostics resolution now consumes the same
      indexed declaration metadata as the no-diagnostics restyle path,
      preserving diagnostic messages while avoiding static property
      reclassification and per-declaration selector-string allocation on each
      matched node. Added parity coverage for unsupported properties and
      missing variables. Release benchmark over 200k diagnostic declaration
      applications measured 138.902ms for reclassification versus 76.267ms
      with indexed metadata (1.8x faster). Follow-up 2026-07-12:
      `StyleRuleIndex` now also precomputes selector diagnostic strings, so
      the diagnostics walk no longer formats compound selectors for every
      matched node. Release benchmark over 500k compound-selector lookups
      measured 45.176ms per-node formatting versus 214.902us from indexed
      strings (210.2x faster).
      Completed 2026-07-13: the remaining theme-default diagnostics and
      no-diagnostics paths now also apply through `IndexedDeclaration`
      metadata, and indexed style resolution uses one diagnostics-optional
      loop. Production restyle/default application no longer re-runs static
      declaration classification per matched node; the old uncached helper is
      retained only for direct declaration diagnostics/tests.
- [x] **`seed_module_theme_variables` allocates two Strings per module token
      per node per pass** — `format!("--{}", name.replace('.', "-"))`
      (`resolve.rs:857-876`). Precompute the CSS-variable-keyed token map once
      per theme load per module and seed by reference.
      Completed 2026-07-05: each `StyleResolver` now caches normalized
      CSS-variable keys and converted token values per module, preserving
      first-writer variable precedence. A release benchmark over 3.2 million
      token insertions measured 237.080ms for per-node normalization versus
      132.686ms from cached entries (1.8x faster).
- [x] **`seed_prop_variables` clones every prop key+value per node**
      (`resolve.rs:599-603`) even though props are per-instance constants for
      the whole pass. Seed once per pass or resolve through a layered lookup
      (props map consulted after scratch) instead of copying.
      Completed 2026-07-09: variable resolution now consults per-node scratch
      first and the resolver's immutable prop map second, preserving local
      custom-property override semantics without seeding clones. Embedded
      `var()`/`prop()` substitution uses the same layered lookup. With 32 props,
      200k release resolutions measured 582.988ms cloning per-node seeds versus
      20.304ms layered (~28.7x faster).
- [x] **`theme_reference_to_token_name` allocates and canonicalizes per
      `var()` reference per declaration per node** (`resolve.rs:1916-1922` +
      `css_custom_property_to_token_name` prefix tables). Double-key theme
      tokens by their CSS custom-property name at theme load, or intern the
      mapping, so hot lookups are a single hash probe.
      Progress 2026-07-09: `StyleResolver` now interns canonical token names
      per reference as `Arc<str>` and the simple string/color/number plus
      diagnostics paths reuse them. A release benchmark over 1M
      `--mesh-color-primary` mappings measured 49.820ms recanonicalizing versus
      15.449ms cached (~3.2x faster). Embedded multi-reference substitution
      now also routes through the resolver cache and the duplicate standalone
      helper was removed. A release benchmark over 300k embedded substitutions
      measured 96.285ms recanonicalizing versus 86.376ms cached (~1.1x faster).
      Follow-up 2026-07-12: `StyleResolver` now also caches resolved theme token
      values, so repeated global-token `var(--...)` paths skip both canonical
      name lookup and `Theme::token` lookup after the first hit. A release
      benchmark over 1M `--color-primary` lookups measured 33.179ms for
      cached-name + theme lookup versus 18.984ms from cached token values
      (1.7x faster). The corrected embedded-reference benchmark using real
      `--color-*` variables measured 202.594ms recanonicalizing versus
      158.496ms cached (1.3x faster). A theme-load double-keyed token map is no
      longer needed for the resolver hot path, but may still be useful if other
      call sites begin resolving CSS-variable token names directly.
- [x] Confirmed mechanism for the existing "pre-bake per-tag prototypes" item:
      `apply_theme_defaults_map_no_diagnostics` re-clones each default's
      property String and re-classifies its value per node per pass
      (`resolve.rs:901-914`), for "base" + tag + module-base + module-tag maps.
      Completed 2026-07-12: diagnostics style resolution now has the same
      per-tag/module theme-default prototype cache as the no-diagnostics path,
      including cached default diagnostics and seeded custom variables. A
      release benchmark over 200k diagnostic default resolutions measured
      1.304s replaying theme string maps versus 29.778ms from cached prototypes
      (43.8x faster).

Structure / correctness:

- [x] **Theme component defaults apply in nondeterministic order.**
      `ComponentDefaults = HashMap<String, String>`
      (`foundation/theme/src/lib.rs:12`) and `apply_theme_component_defaults`
      iterates it per node. A theme declaring an overlapping shorthand +
      longhand pair (e.g. `background` and `background-color`) on the same
      component resolves in random order per process run, and theme-CSS source
      declaration order is lost entirely at parse. Store defaults as an
      ordered `Vec<(String, String)>` preserving source order (CSS last-wins).
      Completed 2026-07-12: `ComponentDefaults` is now an ordered declaration
      collection with serde support for the existing map-shaped JSON/CSS theme
      format. CSS parsing preserves declaration order, duplicate properties
      move to their latest declaration position, and component-default
      iteration now applies authored CSS order deterministically.
- [x] **The diagnostics/no-diagnostics path duplication caused the drift.**
      Four near-identical function pairs (`resolve_node_style_with_attrs*`,
      `apply_theme_defaults_map*`, `apply_declaration_*`) exist so the
      diagnostics path could stay separate; that duplication is exactly where
      the per-node index rebuild survived. When fixing the first item, fold
      diagnostics into a sink parameter (`Option<&mut Vec<StyleDiagnostic>>`)
      on one path so the two cannot diverge again. Completed 2026-07-13:
      indexed style resolution now runs through one inner
      diagnostics-optional loop, indexed declaration application uses one
      optional diagnostics sink, and theme component-default application uses
      the same indexed declaration path for diagnostics and no-diagnostics
      prototype caches. The remaining uncached declaration-with-diagnostics
      helper is outside the production indexed restyle/default path. Verified
      with `cargo test -p mesh-core-elements indexed` and
      `cargo test -p mesh-core-elements theme_defaults`.
- [x] Design note (fine, but document): selector matching has no CSS
      specificity — candidate rules apply in source-index order (last wins),
      and descendant combinators are rejected at parse with a diagnostic
      (`ui/component/src/style.rs:100`). Worth one paragraph in
      `docs/spec/04-styling.md` so authors don't expect specificity semantics.
      Completed 2026-07-13: `docs/spec/04-styling.md` §6.1 already documents
      the supported selector subset, compile-time rejection of descendant/child
      combinators, and the no-specificity source-order cascade contract.

### P. Rendering & paint — 2026-07-04 deep dive

Focused trace of `paint()` → damage assembly → `paint_pixel_regions` →
display-list replay → Skia session → text/glyph/icon caches → buffer. See
`PERFORMANCE_SECTIONS.md` §4. `file:line` as of this scan.

Performance:

- [x] **File-backed icon draws stat() the filesystem every paint, even on
      cache hits.** Every draw computes `raster_file_key` → `file_freshness`
      → `std::fs::metadata` (`render/src/surface/icon.rs:134-145,179-190`),
      and SVG sources add a second freshness check via `svg_file_cacheability`
      (`icon.rs:211`). Freshness is part of the raster cache key, so a hit
      still pays the syscall; `cached_file_resource_opacity` (opaque-region
      derivation) stats again per present (`icon.rs:297-331`). A bar with ~10
      file icons at 60 Hz is 600–1800 blocking syscalls/s on the paint path,
      and a slow filesystem stalls the frame. Fix: TTL the freshness probe
      (re-stat at most every ~1s) or make invalidation event-driven through
      the shell's existing inotify hot-reload watcher, so steady-state paints
      do zero filesystem calls. Named-icon *font glyph* draws are unaffected
      (glyph caches key by path hash + axes). Completed 2026-07-06: file
      freshness probes now use a 1s TTL-backed LRU shared by image loading,
      raster-cache keys, SVG cacheability checks, and cached opacity lookups,
      so steady-state file-backed icon paints reuse the cached `(len, mtime)`
      instead of calling `metadata` per draw. Added focused regression coverage
      proving repeated raster keys reuse one freshness probe inside the TTL and
      still re-stat after expiry. Release-only benchmark over 50k raster keys
      measured 69.051ms with per-draw `metadata` versus 7.274ms with the TTL
      cache (9.5x faster, one real probe).
- [ ] **Child popup surfaces bypass the whole retained pipeline.**
      `paint_child_surface` (`shell/component/shell_component.rs:992-1027`)
      clears the entire child buffer and repaints the popover subtree through
      the immediate-mode `paint_frontend_tree_at_for_module` on every present,
      plus two full-tree walks (`find_node_by_key`, `find_node_bounds_by_key`)
      per child per frame. An open hover menu or quick-settings popover
      full-repaints at frame rate with no display list, no damage, no partial
      present. Route child targets through the same retained display-list +
      damage path as the parent (subtree-scoped), which also deletes the
      duplicate immediate-mode painter (structure item below).
- [ ] **Any non-clean frame bypasses all generation shortcuts.**
      `use_generation_shortcuts` requires `dirty_types.is_empty()`
      (`shell_component.rs:529-537,560-581`), so every interaction/animation/
      script frame runs `RenderObjectTree::update` and display-list entry
      collection as full-tree passes. This is the shell-side counterpart of
      the §N triple-fingerprint item — fixing §N must include widening this
      gate to per-node dirty scoping, not only the fully-clean case.
- [ ] **Rotation transforms allocate a temp `PixelBuffer` per node per
      frame** and recursively repaint the subtree into it before the rotated
      blit (`render/src/surface/painter/tree.rs:380-410`). Any animated
      rotation pays an allocation + full subtree repaint per frame; reuse a
      cached temp buffer keyed by size class. Low priority until rotation is
      used in shipped surfaces. Rejected experiment 2026-07-12: adding a
      reusable scratch `PixelBuffer` slot to `FrontendRenderEngine` preserved
      ownership/recursion safety, but an optimized standalone benchmark that
      mirrored `PixelBuffer` allocation/clear measured 2.586ms for fresh
      allocate+clear versus 341.011ms for scratch reuse over 2M 96x64 buffers.
      The retained buffer must be explicitly cleared every frame, while fresh
      zeroed allocation can be much cheaper in this workload. Do not retry this
      shape without measuring against real rotated subtree painting and memory
      bandwidth, or without a way to track dirty coverage inside the temp.
- [x] **Minor inner-loop allocations in the Skia backend.**
      `execute_commands_on_canvas` allocates clip/layer stacks per batch
      (`painter/backend.rs:479-480`); the gradient shader cache key includes
      absolute rect position (`backend.rs:18`), so an animated/moving gradient
      re-creates its shader every frame and can thrash the 64-entry LRU — key
      by size only and translate the canvas, or accept and document. Progress
      2026-07-06: linear-gradient shaders are now local to the gradient box
      and cached by `(from, to, width, height)`, with the canvas translated for
      drawing. Same-sized moving gradients now keep one cached shader while
      preserving sampled top/bottom colors. Release-only benchmark over 5k
      moving-gradient draws measured 13.653ms with position-churned shader
      creation versus 12.524ms with size-key reuse (1.1x faster, one shader
      creation). Rejected experiment 2026-07-12: replacing the per-batch
      `Vec::with_capacity` clip/layer stacks with a hand-rolled inline stack
      regressed isolated stack bookkeeping badly: 31.812ms for the existing
      Vec path versus 350.183ms inline over 8M four-clip/four-layer batches.
      Clip/layer stack allocation remains open; a future attempt should use a
      proven small-vector implementation or reuse scratch storage. Completed
      2026-07-13: `execute_commands_on_canvas` now uses `SmallVec` for the
      common shallow clip/layer stacks, with inline-capacity coverage and a
      release-only bookkeeping benchmark. `cargo check -p mesh-core-render`
      passes; render test binaries still cannot link in this environment
      because `freetype`/`fontconfig` are missing.

Structure:

- [ ] **Every widget is painted by two parallel implementations.** The
      immediate-mode path (`render_tree*`/`render_node_with_filter`,
      `render_input_node`, `render_slider_node`, `render_icon_node`,
      `render_scrollbars`) duplicates the display-list path
      (`render_display_*` twins in `painter/widgets.rs`, `painter/tree.rs`)
      for input, slider, icon, scrollbar, and text painting. Same
      pair-duplication hazard as §O's diagnostics split — behavior drift
      between parent surfaces (display list) and child popups/tooltips
      (immediate mode) is silent. Converge on the display-list path (unblocked
      by the child-surface item above) and delete the immediate-mode twins.
- [ ] Text stack is healthy (layout LRU + glyph atlas + ellipsis cache with
      `Cow` fast path); remaining text work is the cache-pressure visibility
      + locale-sensitive workload items already tracked from
      `TEXT_RENDERING_TODO.md`. No new text findings.

### Q. Interaction & input — 2026-07-04 deep dive

Focused trace of `handle_component_input` (pointer/scroll/keyboard),
hover/tooltip transitions, element actions, and focus/scroll helpers. This
section already absorbed the B/J optimization passes; findings below are what
remains. `file:line` as of this scan.

Performance:

- [x] **Keyboard input reads and JSON-parses settings files from disk on
      every key event.** `current_keyboard_settings()` calls
      `load_shell_settings()` (`input/keyboard.rs:340-344`), which does up to
      two `fs::read_to_string` + JSON parse + merge (`config/src/lib.rs:374-390`)
      — invoked per `KeyPressed`, per `KeyReleased`, and per `Char`
      (`keyboard.rs:41,167,516,531`, `input/mod.rs:343`). Typing in a launcher
      input costs 2–4 file reads + parses per keystroke, blocking the shell
      thread. Cache `KeyboardSettings` on the component (or shell) and
      invalidate through the existing settings hot-reload/inotify path — the
      same infra module settings reloads already use.
      `resolved_surface_shortcuts` (rebuilt per keypress with locale lookups)
      becomes cacheable the same way.
      Progress 2026-07-06: `FrontendSurfaceComponent::current_keyboard_settings`
      now caches the merged `KeyboardSettings` behind an mtime check of both
      the defaults and user settings paths, so unchanged files skip the
      `fs::read_to_string` + JSON parse + merge entirely and only pay two
      `stat()` calls. A release benchmark over 20,000 calls measured 218.6ms
      reloading every call versus 50.1ms mtime-cached (~4.4x faster).
      Completed 2026-07-06: `resolved_surface_shortcuts` now caches resolved
      keybinds by `KeyboardSettings` + active locale, so repeated key events
      reuse declaration/override/localized-trigger resolution. Release
      benchmark over 50,000 calls with 24 actions measured 693.588ms rebuilding
      each call versus 128.437ms cached (5.4x faster).
- [x] **Click press/release still runs ~5–8 separate full-tree walks.**
      Press: `selectable_text_target_key`, `pointer_event_target_key`,
      `find_node_bounds_by_key`, `find_focusable_at`, then per-kind probes
      (`is_slider_key`/`is_option_key`/`is_radio_key`/
      `is_checkable_choice_key`); release: `pointer_event_target_key`,
      `find_click_handler`, `build_click_event` (`input/mod.rs:52-179`).
      Clicks are rare so this is latency (not throughput), but on large trees
      it's the same pattern the motion path already fixed — extend
      `pointer_hit_test` to also return focusable/selectable/kind/handler info
      in its single traversal.
      Progress 2026-07-11: `pointer_event_target_key` already ran
      `find_focusable_at` once internally, and the press handler immediately
      called `find_focusable_at` a second time on the same point to pick the
      focus target — a duplicate full-tree walk every press. Replaced both
      call sites with a fused `pointer_event_target_with_focus` free function
      that returns the click-target key and the focusable key from one walk.
      Added parity tests (focusable-with-handler, click-only fallback,
      no-target) and a release-only benchmark; the local dev-shell run
      measured 3.156ms for the duplicate-walk path versus 1.438ms fused over
      20k presses on a 200x12 grid (2.2x faster). The remaining walks
      (`selectable_text_target_key`, `find_node_bounds_by_key`, per-kind
      probes, release-path `pointer_event_target_key`/`find_click_handler`)
      are still separate; full fusion into `pointer_hit_test` remains open.
      Progress 2026-07-11: `selectable_text_target_key` ran `find_node_path_at`
      once to get the depth-many key path, then called `find_node_by_key`
      separately for *each* key in that path — twice over (once for the
      interactive-ancestor check, once for the selectable-text search) —
      turning every press into an O(depth × tree) walk instead of O(depth).
      Rewrote it to resolve the whole path in one `find_nodes_by_keys` call
      (already used by hover-transition dispatch for the same reason) and
      converted it to a free function alongside the fused press-target lookup.
      Added correctness tests (plain selectable text, interactive-ancestor
      short-circuit, non-selectable text, and old-vs-new parity on a deep
      chain) and a release-only benchmark; the local dev-shell run measured
      169.032ms for the per-key walk versus 28.557ms fused over 2k lookups on
      a 40-deep chain with 200 padding siblings (5.9x faster).
      Progress 2026-07-12: pointer press targeting now uses a fused
      `pointer_press_hit` traversal that returns the press target, focusable
      target, target node, and bounds together. The press handler consumes the
      resolved target for pointer-down bounds, slider detection/change-handler
      checks, option/radio/checkable classification, and initial slider value
      calculation instead of immediately re-walking the tree for each. Added
      parity coverage for focusable targets and non-focusable clickable
      ancestors plus a release-only benchmark; the local dev-shell run measured
      3.844s for the old multi-walk press lookup versus 3.170ms fused over 20k
      clickable-grid presses (1212.6x faster). Remaining release-path
      `pointer_event_target_key`/`find_click_handler`, click-event node
      resolution, and some activation helpers still do separate walks.
      Follow-up 2026-07-12: pointer release capture now short-circuits when the
      pointer is still inside the stored press bounds, avoiding an unnecessary
      release hit-test on ordinary clicks. The click dispatch path also reuses
      stored press bounds and an already-resolved target node for menu/item
      classification, click-event construction, and click/activate handler
      checks. Added release-capture parity tests plus a release-only benchmark;
      the local dev-shell run measured 1.529ms for unconditional release
      hit-testing versus 168.599us with the bounds short-circuit over 20k
      releases (9.1x faster). Remaining: release outside press bounds still
      falls back to `pointer_event_target_key`, and some activation helpers
      still do their own ancestry/descendant walks.
      Follow-up 2026-07-12: release fallback outside the stored press bounds
      now uses the fused `pointer_press_hit` path instead of the legacy
      `pointer_event_target_with_focus` multi-walk. Added a release-only
      non-focusable clickable-grid benchmark; the local dev-shell run measured
      2.238s for the legacy multi-walk fallback versus 2.884ms with the fused
      press hit over 20k releases (775.9x faster). Remaining activation helper
      ancestry/descendant walks are still separate.
      Follow-up 2026-07-12: press targets now snapshot their release-dispatch
      metadata (bounds, tag/current-target payload, activation classification,
      click/activate handlers and pre-bound args) so ordinary same-bounds
      release dispatch avoids re-walking the tree for node lookup, bounds
      lookup, classification, and handler resolution. Added a release-only
      metadata benchmark; the local dev-shell run measured 2.503s for the old
      tree lookup/reconstruction path versus 18.997us from the press snapshot
      over 20k worst-case releases (131766.2x faster for that isolated
      metadata path). Remaining activation helper ancestry/descendant walks
      are still separate.
      Follow-up 2026-07-12: checkable switch/checkbox press activation now
      reads `checked` state from the already-resolved press target node instead
      of re-walking the tree by key inside `toggle_checked_value`. Added a
      release-only benchmark; the local dev-shell run measured 4.989s for the
      key lookup path versus 1.076ms with the resolved node over 200k
      worst-case toggles (4637.5x faster for that isolated state lookup).
      Remaining option/radio activation ancestry/descendant walks are still
      separate.
      Follow-up 2026-07-12: option/radio pointer activation now also consumes
      the already-resolved press target for the initial disabled/value read,
      while preserving the existing ancestor/descendant group behavior. Added
      a release-only benchmark; the local dev-shell run measured 5.068s for
      the key lookup path versus 3.942ms with the resolved node over 200k
      worst-case activations (1285.6x faster for that isolated target-state
      lookup). Broader option/radio group indexing remains a future structural
      optimization rather than part of the original press/release multi-walk
      hot path.
- [x] **Scroll events do two extra walks** — `find_scrollable_at` then
      `find_node_by_key` for limits (`input/mod.rs:307-309`); fold the
      scrollable ancestor + limits into the fused hit-test result.
      Progress 2026-07-10: added `find_scrollable_at_with_limits`, preserving
      the legacy key-only API while letting wheel input consume the scrollable
      key and max offsets from the same traversal. Added parity coverage and a
      release-only benchmark; the local dev-shell run measured 1.578s for
      key-then-lookup versus 311.309ms fused over 200k scroll hits (5.1x
      faster).
      Follow-up 2026-07-12: scroll-handler dispatch now uses a fused
      `pointer_event_handler_hit(..., "scroll")` traversal that returns the
      nearest handler node and bounds directly. This removes the path
      allocation, per-key `find_event_handler` tree walks, duplicate handler
      probe, node lookup, and bounds lookup before calling `onscroll`. Added
      parity coverage and a release-only benchmark; the local dev-shell run
      measured 2.610s for the old path/key-walk dispatch lookup versus 1.600ms
      fused over 20k scroll-handler hits (1630.5x faster).
- [x] Minor: `apply_element_actions` cloned the whole `ref_node_keys`
      HashMap per action batch (`interaction_state.rs:91`). Progress
      2026-07-10: action application now temporarily moves the ref lookup map
      out of the `RefCell` and restores it after resolving the drained batch,
      avoiding clone-per-batch while preserving the same resolver semantics.
      Added ref-table preservation coverage and a release-only benchmark; the
      local dev-shell run measured 1.837s for cloning a 512-entry map versus
      1.494ms for move/restore over 100k batches (~1230x faster).
- [x] Minor: hover-change path cloned `Vec<String>` paths
      (`input/mod.rs:214-240`). Progress 2026-07-10: pointer move now takes
      ownership of the path produced by `pointer_hit_test`, swaps it into
      component hover state, and pointer-leave takes the stored path instead
      of clone-then-clear.
      Added a release-only benchmark; the local dev-shell run measured 1.600s
      for the old clone shuffle versus 1.042s for move/replace over 500k path
      updates (1.5x faster).
      Follow-up 2026-07-12: hover transition dispatch now borrows the incoming
      `new_path` before moving it into component state, removing the remaining
      `current_path = self.hovered_path.clone()` snapshot while preserving
      state restoration before handler errors propagate. Updated the
      release-only benchmark; the local dev-shell run measured 1.574s for the
      old clone-shuffle path versus 495.624ms for move/replace without the
      dispatch snapshot over 500k path updates (3.2x faster).
- [x] Confirmation for the tracked slider-drag item (J): the unconditional
      `invalidate_script_state()` per coalesced drag motion is at
      `input/mod.rs:193-200` with a comment explaining why state-dirty
      detection was insufficient — the fix needs slider knob position painted
      from shell-owned `slider_values` via the STATE path plus a paint-only
      text update, exactly as the J item describes.
      Confirmed complete 2026-07-12: handlerless slider press/move paths now
      use interaction restyle, while sliders with change/release handlers keep
      script invalidation for reactive labels. Existing policy coverage asserts
      both paths, and the release-only benchmark reports 790.919ms forced
      script rebuild versus 213.822ms retained interaction repaint over 200
      handlerless drag frames (3.7x faster).

Structure:

- [ ] Interaction identity is string-keyed end to end (`hovered_path:
      Vec<String>`, `focused_key`, `scroll_offsets`, `input_values`,
      `slider_values` all keyed by `_mesh_key` strings). This is the consumer
      side that keeps the §N "identity travels as a string attribute" problem
      alive; the NodeId migration should convert these maps together with the
      metrics/refs publication so the string keys can finally disappear.
- [ ] Otherwise healthy: pointer-motion is fused single-traversal with
      coalescing, hover dispatch resolves all transitioning nodes in one walk,
      scroll animations early-out when idle, stale-target pruning is
      probe-based. No further structural findings.

### R. Script runtime & Lua boundary — 2026-07-04 deep dive

Focused trace of `call_handler` → `sync_state_from_lua` → `ScriptState` →
`refresh_module_object`, plus the VM pool and backend runtime. The G-item
optimizations (write-log discovery, side-channel flag, cached self table,
proxy seen-cache) are confirmed in place; findings below are what remains.
`file:line` as of this scan.

Performance:

- [x] **`refresh_module_object` re-serializes the entire component state per
      handler call for every proxy-bearing component.** Any component that
      `require`s a service interface registers state proxies, so
      `has_proxies()` is true and the generation skip never applies
      (`context/runtime.rs:1777-1793`). Every handler and render hook then
      pays: `state.snapshot()` with proxies — which **bypasses the snapshot
      cache and deep-clones every variable's JSON** plus invokes every proxy
      getter (`context/state.rs:222-231`) — followed by a full JSON→Lua
      conversion and a `module.state` table write. And per
      `docs/modules/frontend/core/README.md:64`, `module.state` is a legacy
      v1.12 compatibility lane; no shipped module reads it. Verify no internal
      consumer remains, then delete the refresh (and the lane) per the
      no-backward-compat rule — likely the single largest remaining boundary
      cost for service-connected components.
      Completed 2026-07-09: verified no shipped module consumes
      `module.state`/`module.exports`, removed both legacy tables and all
      refresh/export synchronization, and retained `module.events` as the
      supported named-event API. Host-seeded values remain direct component
      globals. A proxy-bearing 65-field release benchmark over 20k legacy
      mirrors measured 1.476s for snapshot + JSON→Lua serialization versus
      9.497µs of remaining generation bookkeeping (~155k× difference).
- [ ] **The sync "fast path" still round-trips every known global per
      handler.** For each user global: env read + `from_value` Lua→JSON
      conversion + `state.set` deep-compare, changed or not
      (`context/runtime.rs:1678-1687`). The write log fixed discovery only.
      Because Luau `__newindex` does not fire for existing table keys, a true
      per-write log needs `_ENV` to become a forwarding proxy (empty table
      with `__index`/`__newindex` to a backing store) — or invert ownership:
      keep values in Rust and expose globals through the proxy so there is no
      sync at all. Measure script read-through cost first; pairs with the
      v1.17 per-thread-VM work.
      Progress 2026-07-09: known scalar globals now compare borrowed Lua
      bool/integer/number/string values directly against current JSON state and
      skip `from_value` plus `ScriptState::set` when unchanged; tables and
      changed values retain the conservative conversion path. With 512
      unchanged numeric globals over 5k handler syncs, release time fell from
      468.867ms to 410.951ms (~1.14x faster). Avoiding the `_ENV` read itself
      still requires the forwarding-proxy architecture described above.
- [x] **`ScriptState::snapshot()` with proxies has no caching.** The
      non-proxy branch caches by generation; the proxy branch rebuilds and
      deep-clones everything on every call (`state.rs:196-231`). Even after
      the `module.state` deletion, remaining `snapshot()` callers pay this —
      cache the variables portion by generation and overlay proxy getters.
      Completed 2026-07-09: `snapshot()` now always obtains the local-variable
      object through the generation cache, then overlays fresh proxy getter
      values for proxy-bearing states. Added regression coverage proving proxy
      values remain live while local variables are preserved. A release
      benchmark over 20k proxy-bearing snapshots with 128 local values measured
      455.840ms rebuilding locals versus 385.254ms from the cached variable
      snapshot (~1.2x faster).
- [x] Minor: `sync_module_exports_from_lua` runs per sync (module table read
      + `from_value` + `set`) even for components that export nothing
      (`runtime.rs:1765-1775`); record "has exports" once at script load and
      skip. Removed with the legacy `module.exports` lane on 2026-07-09.

Structure:

- [x] **Legacy `module.state` / `module.exports` lanes.** Documented as
      compatibility-only (`docs/modules/frontend/core/README.md`), but they
      still drive per-handler work (items above). Audit consumers and remove
      per the no-backward-compat rule; if `module.exports` is still the
      mechanism behind component exports, rename/keep that half explicitly
      and document it as current, not compat.
- [ ] Healthy: `LuaVmPool` sandboxing with baseline-global capture, cached
      lifecycle self table, flag-gated side channels, storage read tracking,
      interface-proxy seen-field cache, backend snapshot only on emit paths.
      No further findings.

### S. Events, services & backends — 2026-07-04 deep dive

Focused trace of `broadcast_service_event` → dedup/validation → delivery,
the `InterfaceRegistry`, and the backend service loop. `file:line` as of this
scan.

Performance:

- [x] **`InterfaceRegistry::resolve` deep-clones the entire interface catalog
      on every call.** `resolve()` goes through `catalog()`, which clones the
      full contracts map **and** providers map (every contract's state fields,
      events, and commands for every interface)
      (`extension/service/src/interface.rs:54-56,86-91`), then clones the
      matched contract again (`interface.rs:126-133`). It is called per
      accepted service state update (`validate_service_state_shape`,
      `shell/runtime/service_state.rs:228`), per named interface event
      (`service_state.rs:243`), and per service command dispatch
      (`shell/runtime/request.rs:774,814`). Every audio update and every
      volume command deep-clones every registered contract. Fix: resolve
      directly under the read lock and return `Arc<InterfaceContract>`;
      keep `catalog()` for the debug/discovery paths that genuinely want a
      snapshot.
      Completed 2026-07-05: registry contracts are stored behind `Arc`, and
      `resolve()` now looks up contracts/providers directly under read locks
      instead of materializing a catalog snapshot. `has()` and
      `list_interfaces()` likewise query registry maps directly. Explicit
      `catalog()` calls retain owned snapshot semantics for diagnostics and
      script setup. A release benchmark with 64 contracts (32 methods each)
      over 10k resolutions measured 879.6ms for snapshot resolution versus
      1.20ms for direct registry resolution (~730x faster).
- [ ] **Contract validation re-derives typed information per event.**
      `json_value_matches_contract_type` allocates a lowercased String per
      field per update (`service_state.rs:401-415`), and named-event payloads
      re-parse the inline schema **string** on every event
      (`parse_inline_object_schema`, `service_state.rs:345,375-395` — also
      hand-rolled string parsing, which project policy treats as migration
      debt). Precompile contract field types and event schemas into typed
      enums at contract-registration time; validation becomes match arms with
      zero allocation.
      Progress 2026-07-05: primitive type matching no longer allocates a
      lowercased `String`, and inline event-schema parsing borrows field names
      and types instead of allocating two strings per field. A release
      benchmark over 1M type checks measured 12.56ms allocating versus 5.96ms
      allocation-free (~2.1x faster). Registration-time typed schema
      precompilation remains open. Progress 2026-07-10: shell-side contract
      validation now caches compiled inline event schemas and contract type
      classifications, so steady-state named interface events reuse typed
      field descriptors instead of reparsing the schema string. A release
      benchmark over 300k four-field event validations measured 45.182ms
      parse-per-event versus 15.958ms cached (~2.8x faster). Moving the
      compiled descriptors onto the registered contract remains open. Added
      2026-07-25: steady-state validation-cache hits now borrow the registered
      contract's interface name for the map probe and clone it only when
      replacing a cache entry. A release benchmark over 2M hits measured
      44.67ms with the per-hit clone versus 25.18ms with the borrowed lookup
      (1.77x faster); the relative speedup is checked by the canonical gate.
- [ ] Minor: `canonical_interface_name` / `service_name_from_interface`
      allocate fresh Strings 2–3× per event across normalize/record/profiling
      (`service_state.rs:44,92`, `interface.rs:95-118`); thread the canonical
      name through instead of re-deriving, or intern interface names (v1.23).
      Progress 2026-07-09: canonical names now use a `Cow<str>` helper that
      borrows already-qualified interfaces, normalized service events carry
      the canonical name forward into record/profiling, and allocation occurs
      only when a short alias needs the `mesh.` prefix or state is inserted.
      Over 2M canonical-name calls, release time fell from 20.827ms owned to
      6.446ms borrowed (~3.2x faster). Runtime event observation now also
      borrows the `mesh.`-stripped service segment rather than allocating once
      per component/runtime check; 2M projections measured 1.921ms owned versus
      1.267ms borrowed (~1.5x faster). Progress 2026-07-10: service-event
      normalization now reuses the owned incoming name when it is already
      canonical, avoiding one extra allocation before provider/status checks.
      A release benchmark over 2M canonical runtime names measured 32.137ms
      borrowed-to-owned versus 25.147ms owned-reuse (~1.3x faster). Some
      callers that retain names still use the generic owned API. Progress
      2026-07-10: per-interface service capability caches now include the
      control capability, and service-command dispatch borrows the cached
      capability while reusing one canonical interface name through support,
      optimistic-state, provider, and debug-call bookkeeping. A release
      benchmark over 1M control-capability lookups measured 27.754ms formatting
      versus 23.994ms cached clone (~1.2x faster). Remaining work is broader
      API cleanup for retained interface names outside the command path.
      Progress 2026-07-10: service update delivery now threads the cached short
      service name into state writes for live delivery, locale seeding, and
      cached replay into new runtimes, avoiding another canonical-interface to
      service-name projection per receiving runtime. A release benchmark over
      200k state writes measured 66.567ms projected-name versus 61.055ms
      borrowed-name (~1.1x faster). Progress 2026-07-12:
      `apply_service_update` now also uses the borrowed `Cow` projection for
      generic callers instead of allocating an owned projected name before
      immediately passing it by reference. A release benchmark over 200k state
      writes measured 64.151ms owned projection versus 61.845ms borrowed
      projection (~1.04x faster); explicit pre-borrowed-name state writes
      remain slightly faster at 61.472ms.

Structure:

- [ ] Concrete citation for the tracked "eliminate service-specific Rust
      branches" item: the hardcoded `mesh.audio` optimistic-mute merge lives
      in `normalize_service_event` (`service_state.rs:66-75`) and
      `apply_optimistic_audio_muted_state` (`service_state.rs:137-165`).
      The generic replacement is an optimistic-state declaration in the
      interface contract (field + command linkage) so core stays
      service-agnostic.
- [ ] Healthy/confirmed: shell-boundary payload dedup before delivery,
      wake-level coalescing with barriers, backend-side dedup
      (`publish_changed_update` + `last_payload`), stream line batching per
      program, `Arc<Event>` bus. The open C items (shell-side subscription
      index, push-based host API primitives) remain the section's structural
      backlog.

### T. Layout — 2026-07-04 deep dive

Focused trace of `compute_incremental` → retained style sync → Taffy compute →
text measurement. Confirms the F-item paint-only fast path is in place
(`layout.rs:347-355`). `file:line` as of this scan.

Performance:

- [x] **Unconditional `set_style` per node defeats Taffy's internal caching on
      every layout-dirty frame.** `update_retained_node_styles` converts all
      ~60 style fields (`taffy_style_for_node`) and calls
      `state.tree.set_style` for **every** node whenever layout is dirty
      (`ui/elements/src/layout.rs:811-855`), and `set_style` invalidates that
      node's Taffy layout cache — so one changed node forces Taffy to
      recompute as if everything changed. The retained tree already computes
      per-node STYLE/LAYOUT dirty flags (§N); feeding them here so only dirty
      nodes get converted + `set_style` is the mechanism that makes the
      existing "dirty-node-only sync" item (F) pay off twice: skips the
      conversion walk *and* preserves Taffy's caches for clean subtrees.
      Rejected experiment 2026-07-12: checking `tree.style(id) == new_style`
      before `set_style` without per-node dirty bits measured slower in an
      optimized direct Taffy microbenchmark (46.115ms unconditional
      `set_style` versus 51.642ms skip-equal over 2k×512 equal-style updates),
      so this needs the retained dirty-bit feed rather than an equality guard.
      Completed 2026-07-12: `RetainedWidgetTree` now derives a
      layout-relevant dirty `NodeId` set from the finalized tree before the
      retained-tree update, falling back to the full path on structural
      uncertainty. `LayoutEngine::compute_incremental_with_dirty_nodes` uses
      that set to call `set_style`/`mark_dirty` only for dirty nodes while
      still refreshing text measurement context and output layout maps for
      all retained nodes. Added retained-layout parity coverage for the
      narrow dirty-node path. Verification: `cargo test -p mesh-core-elements
      retained_layout` passes; shell crate verification is still blocked by
      the missing system `xkbcommon.pc` dependency from
      `smithay-client-toolkit`.
- [x] **Text measurement clones the content String twice per node per pass.**
      `update_text_context`/`build_taffy_tree` clone every text node's
      `content` into `TextMeasureData` per layout-dirty and structural pass
      (`layout.rs:857-884,580-596`), and `TextMeasureKey::new` clones it
      **again** per measure probe — including on cache hits, since the owned
      key is built just to probe the LRU (`layout.rs:119-130`). Fix: share
      content as `Arc<str>` (the §N `Arc<str>` payload item's layout face) and
      probe the intrinsic cache with a borrowed/hashed key instead of an owned
      one.
      Completed 2026-07-09: `TextMeasureData` and `TextMeasureKey` now share
      content through `Arc<str>`, leaving one node-attribute-to-measurement
      allocation per layout sync and making cache-key construction a pointer
      clone. A 376-byte string benchmark over 1M iterations measured 28.481ms
      for two `String` clones versus 9.820ms for `Arc` build+clone (~2.9x
      faster). Text content-change measurement regression coverage passes.
- [x] **Structural reconcile is string-keyed and clone-heavy.**
      `reconcile_retained_taffy_node` clones each node's `_mesh_key` String
      (`layout.rs:773-810`), `collect_mesh_keys` clones every key into a
      `HashSet<String>` per structural pass (`layout.rs:901-908`), and the
      stale sweep clones + length-sorts keys (`layout.rs:706-722`).
      Progress 2026-07-09: existing retained nodes now borrow `_mesh_key`
      during lookup and clone only on insertion; the live-key set borrows from
      the widget tree, so only genuinely stale keys are cloned for ordered
      removal. Add/remove/reorder parity tests pass. A 1,024-key release
      benchmark over 5k collections measured 219.204ms cloned versus 70.786ms
      borrowed (~3.1x faster). Completed 2026-07-09: retained Taffy identity is
      now keyed by stable `NodeId`; structural stale removal finds stale roots
      through Taffy's parent links and removes each subtree once. Five retained
      add/remove/reorder/style/layout parity cases pass. A 5M-lookup release
      benchmark measured 86.858ms for long String keys versus 47.315ms for
      `NodeId` (~1.8x faster).

Structure:

- [x] **The LAYOUT-03 string-keying rationale is obsolete.**
      `PerSurfaceLayoutState.node_map` is keyed by `_mesh_key` String with a
      comment "NOT ephemeral NodeId per LAYOUT-03" (`layout.rs:144-146`) — but
      runtime NodeIds are no longer ephemeral: they are stable hash-chained
      ids derived from the same key paths (§J progress, `runtime_tree.rs`).
      Re-keying `node_map` by `NodeId` removes every string clone above and
      the per-node hash of long key strings in `retained_taffy_id`
      (`layout.rs:910-915`). Do together with the §Q interaction-map NodeId
      migration so `_mesh_key` strings have no remaining hot consumers.
      Completed for retained layout on 2026-07-09; interaction/refs maps remain
      separate follow-up consumers of `_mesh_key`.
- [x] Healthy/confirmed: paint-only frames skip all layout sync; fresh
      `node_map`/`text_nodes` maps per pass were measured (scratch reuse
      rejected 2026-07-04); intrinsic text cache is LRU-bounded; Taffy
      diagnostics are report-gated. Confirmed 2026-07-12 while closing the
      retained dirty-node style-sync path.

### U. Presentation & memory — 2026-07-04 deep dive

Focused trace of `present_with_damage` → SHM pool copy → `attach_shm_buffer` →
commit, plus popup promotion, scale/blur/input-region protocol handling, and
input normalization in `crates/core/presentation`. Existing H items (direct
Skia-into-SHM paint, size-class pools, `copy_bgra_to_canvas` cites) still
stand; findings below are additional. `file:line` as of this scan.

Performance:

- [x] **Per-buffer pending damage is a single bounding rect, which forces the
      SHM copy to be a union.** `SurfaceShmBuffer.pending_damage` is
      `Option<DamageRect>` (`presentation/src/wayland_surface/backend.rs:73-76`),
      accumulated via `union_damage` (`backend.rs:270-283`), and
      `present_with_damage` folds the frame's multi-rect damage into one union
      before the copy (`backend.rs:1174-1183`, the "Pitfall 1" comment). Two
      small disjoint changes on one surface — clock text at the left of a bar
      plus a volume icon at the right — memcpy the entire span between them
      every frame, even though the `damage_buffer` protocol calls downstream
      are correctly per-rect. Making `pending_damage` a small bounded rect list
      (same 16-rect cap as `MAX_PROTOCOL_DAMAGE_RECTS`) lets the copy loop run
      per rect and shrinks steady-state SHM traffic to the actual changed
      pixels. Pairs with the H direct-paint item; whichever lands first should
      carry the rect-list change.
      Completed 2026-07-05: each SHM buffer now retains an inline bounded list
      of up to 16 physical damage rects and copies each region independently;
      overflow collapses safely to one union. Protocol damage includes every
      region actually refreshed on a reused buffer. A two-edge-rect benchmark
      over 1,000 1920x100 frames measured 16.25ms for bounding-union copies
      versus 3.47ms for rect-list copies (~4.7x faster in the debug profile).
- [x] **kde_blur region is re-created and re-committed on every present while
      blur is active.** `present_with_damage` unconditionally creates a fresh
      `Region`, calls `set_region` + `commit` per frame whenever
      `entry.blur_region` is `Some` (`backend.rs:1192-1215`) — the shell-side
      gate (`last_region_state` in `runtime/render.rs:900-930`) only gates
      `update_blur_region`, not the per-present protocol churn, because the
      backend re-commits from stored state each frame. A surface with an
      animated element and a static backdrop-blur pays wl_region create +
      2 protocol requests per frame for a region that never changes. Track the
      last-committed rect on `SurfaceEntry` and skip when unchanged (the
      `input_region_dirty` pattern two blocks below it is the right shape —
      blur is the one region type that didn't get it).
      Completed 2026-07-05: `SurfaceEntry` now tracks blur-region dirtiness;
      unchanged presents skip region creation and KDE blur protocol commits,
      while region changes and removal still commit exactly once. Regression
      coverage proves 1,000 unchanged presents require one blur update.
- [ ] **Input normalization allocates a String per event via a linear surface
      scan.** Every pointer/keyboard event calls `surface_id_for_wl_surface`,
      which iterates all surfaces comparing `wl_surface` handles and clones the
      id String (`wayland_surface/state.rs:314-322`, called from
      `handlers.rs:217` per pointer-frame event, `handlers.rs:438,461` for
      keyboard focus). Motion events then carry that String into
      `DevWindowEvent`, the shell re-allocates it again in `dispatch_wayland`
      (`event_surface_id(&event).to_string()`, `runtime/wayland.rs:24`), and
      key repeat clones surface-id + key name per synthesized event
      (`state.rs:19-29`). Coalescing caps what reaches the shell but every raw
      Wayland event still pays the scan + clone. Store the surface id as
      `Arc<str>` on `SurfaceEntry` (or a numeric id + side table) so the lookup
      is a pointer clone; `keysym_name`/`normalize_keysym_name` String
      allocation per key event (`handlers.rs:561-585`) and the lowercase alloc
      in `is_non_repeating_key` (`state.rs:336-348`) fold into the same pass.
      Progress 2026-07-08: Wayland state now maintains a `wl_surface`
      `ObjectId` → surface id index alongside the owned surface map, so raw
      pointer, keyboard-focus, layer-close, and popup-dismissal events avoid
      linearly scanning all surfaces before routing. Public `DevWindowEvent`
      payloads remain `String`-based, so the remaining clone/API cleanup and
      key-name allocation pass are still open. A release-only benchmark over
      500k lookups across 128 surfaces measured 13.141ms for the scan path
      versus 0.715ms indexed (18.4x faster).
      Progress 2026-07-08: key-repeat filtering no longer lowercases each
      key name to detect modifiers/non-repeat keys; it now uses borrowed ASCII
      case-insensitive equality/window checks. Release benchmark over 1M
      eight-key batches measured 323.835ms for lowercase allocation versus
      61.248ms borrowed (5.3x faster). `keysym_name` allocation and public
      event payload `String` clones remain open. Progress 2026-07-12:
      key press repeat setup now builds repeat state from borrowed
      `surface_id`/key-name inputs and clones only when a repeat state is
      actually retained; non-repeating key events move the owned event
      surface/key strings directly into `DevWindowEvent` instead of cloning
      them and dropping the originals. Added repeat-state coverage and a
      release-only benchmark; the local dev-shell run measured 16.578ms for
      the old clone-before-schedule shape versus 7.198ms borrowed over 500k
      non-repeating key presses (2.3x faster for that isolated repeat setup
      path). `keysym_name` allocation and public event payload `String` clones
      remain open. Progress 2026-07-13: Wayland `keysym_name` now returns a
      `Cow<'static, str>` and `normalize_keysym_name` borrows common xkb names
      through repeat filtering/release matching, only owning the key name at
      the public `DevWindowEvent` boundary or for raw numeric fallbacks.
      Focused presentation tests remain blocked in this environment by the
      missing `xkbcommon.pc` system dependency; source check confirms
      `xkeysym::Keysym::name()` returns `Option<&'static str>`. The remaining
      cleanup is the public `String` event payload shape.
- [ ] **Child popup targets force a full-buffer present every frame.**
      `paint_and_present_child_surface` sets `force_full_present = true`
      unconditionally after each child paint (`shell/runtime/render.rs:789-791`),
      so even if the popover subtree gained retained damage tracking (§P child
      item), presentation would still upload the full buffer. This is the
      presentation-side half of the §P "child popups bypass the retained
      pipeline" item — fix them together, otherwise the display-list work
      shows no SHM win.
      Progress 2026-07-08: child popup targets now force full present only for
      first/resized buffers or backend scale/full-redraw requests. Steady child
      frames carry child-local damage translated from the parent component's
      retained present damage, and the test backend records damage payloads for
      regression coverage. The focused child-popup test path reduced a steady
      child present from full `72x32` damage (2,304 logical px) to `12x7`
      damage (84 logical px), a 27.4x smaller present/upload region. The
      deeper child-subtree retained-paint path remains open: child buffers are
      still repainted eagerly before presenting sparse damage.
- [x] **`wait_for_surface_configure` runs up to 10 blocking roundtrips on the
      shell thread.** Called from `present_with_damage` (`backend.rs:1130`)
      and `surface_size` (`backend.rs:1324`) whenever the surface is not yet
      configured (`backend.rs:1405-1432`). Fine for first map, but a
      compositor that delays configure (or a dead popup) stalls the whole
      frame loop for 10 round trips; every other surface's present waits
      behind it. Bound it by deadline instead of roundtrip count, or return
      not-ready and let the render loop retry on the next Wayland wake (the
      loop already wakes on the connection fd).
      Progress 2026-07-08: configure waiting is now deadline-bounded at 2ms.
      The backend flushes and dispatches pending events, reads Wayland events
      only while the connection is ready within the remaining budget, and then
      returns to the render loop if the surface is still unconfigured. This
      removes the previous worst case of 10 blocking roundtrips on the shell
      thread; delayed/dead configure now costs at most the 2ms local budget per
      attempt before other surfaces and IPC work can continue. Completed
      2026-07-13 verification: the shipped backend is deadline-bounded by
      `SURFACE_CONFIGURE_WAIT_DEADLINE` and polls the Wayland fd until either
      the surface configures or the deadline expires. The deadline is now
      500ms, not 2ms, because the shorter budget regressed first-configure
      sizing on startup; the old fixed 10-roundtrip loop is gone.
- [x] Minor per-present allocations: `attach_shm_buffer` builds two
      `Vec<DamageRect>` per present (`backend.rs:334-343`) and
      `protocol_damage_rects` re-allocates via `to_vec` even in the ≤16
      passthrough case (`backend.rs:569-582`) — smallvec/iterate-in-place;
      `surface_config_fingerprint` is a fourth hand-rolled byte-at-a-time FNV
      hasher (`backend.rs:142-161`), the presentation face of the §N
      hasher-drift item.
      Progress 2026-07-05: physical scaling and clipping are fused into one
      vector build, and the common <=16-rect protocol path borrows the damage
      slice instead of allocating with `to_vec`. A debug microbenchmark over
      1M four-rect passthroughs measured 36.09ms cloned versus 8.97ms borrowed
      (~4.0x faster); the release run was blocked by a full build volume.
      Progress 2026-07-08: the fused clipped-damage scratch in
      `attach_shm_buffer` now uses inline `SmallVec` storage, keeping the
      common <=16 rect path allocation-free through scaling, clipping, copied
      damage extension, and protocol-damage borrowing. Release benchmark over
      1M six-rect clipped scratch builds measured 45.497ms for heap `Vec`
      versus 16.218ms for `SmallVec` (2.8x faster).
      Progress 2026-07-08: `surface_config_fingerprint` now overrides
      primitive `Hasher::write_*` methods instead of falling back to
      byte-at-a-time hashing for every numeric config field. Release benchmark
      over 2M config fingerprints measured 27.644ms for byte writes versus
      5.309ms for primitive writes (5.2x faster).

Structure:

- [x] Healthy/confirmed: SHM pool reuse with per-buffer pending-damage
      refresh and the busy-buffer overflow slot (`backend.rs:265-316`);
      surface config fingerprint gating with the keyboard-only reconfigure
      carve-out (`backend.rs:198-227,454-469`); popup reconcile gated on
      `PopupConfig` equality shell-side (`runtime/render.rs:629-649`); opaque/
      input/blur region *updates* gated by display-list generation shell-side
      (`runtime/render.rs:900-930`); input region applied lazily with a dirty
      flag so it survives configure/remap ordering (`backend.rs:1220-1239`);
      frame-callback wait treated as a hint with a 50 ms escape hatch
      (`backend.rs:63,401-406,1132-1146`); `wait_for_events` blocks on Wayland
      fd + shell eventfd together with no spin (`backend.rs:1510-1602`);
      pointer/scroll coalescing at the engine boundary
      (`presentation/src/lib.rs:427-481`). The dev-window backend is dev-only
      and was not audited for hot-path cost. Confirmed 2026-07-13 against the
      current presentation backend; existing regression coverage includes
      disjoint pending-damage preservation/collapse, keyboard-only configure
      retention, and unchanged blur-region dirtiness.

### V. Shell orchestrator, threading & startup — 2026-07-04 deep dive

Focused trace of `Shell::run` (event loop, wake scheduling, message
coalescing), `render_components` orchestration, `dispatch_wayland`, reload
gating, and the discovery → catalog → mount startup path. The K threading
items (parallel paint, pipelining, blocking IO off-thread) and H startup item
(parallel module compile) still stand; findings below are additional.
`file:line` as of this scan.

Performance:

- [x] **Every top-level surface gets a deep clone of the entire compiled
      frontend catalog at startup.** `FrontendCatalog` is a plain `Clone`
      struct holding every `CompiledFrontendModule` (parsed templates, styles,
      scripts for *all* frontend modules; `shell/component/catalog.rs:11-21`),
      and `load_frontend_components` passes `frontend_catalog.clone()` to
      each `FrontendSurfaceComponent` (`shell/discovery.rs:366-377`) after
      `top_level_surfaces()` has already cloned every matching entry once more
      (`catalog.rs:148-163`). With N surfaces the shell holds N+1 full copies
      of every compiled module for the life of the process — startup time and
      resident memory both scale as catalog × surfaces. Wrap the catalog in
      `Arc<FrontendCatalog>` (it is read-only after build; hot reload can
      rebuild-and-swap the Arc). Same call site also hands each component its
      own deep `interfaces.catalog()` clone (`discovery.rs:375`,
      `extension/service/src/interface.rs:86-91`) — the startup face of the
      §S resolve-clone item; fix both with the same `Arc` treatment.
      Progress 2026-07-05: the compiled `FrontendCatalog` is now shared by all
      top-level surfaces through `Arc`; source reload uses copy-on-write via
      `Arc::make_mut`. This removes the persistent N+1 deep copies of every
      compiled frontend module. Completed later 2026-07-05: the interface
      catalog is also constructed once and shared through every surface,
      embedded `ScriptContext`, and Lua lookup closure. A release benchmark
      with 64 contracts (32 methods each) over 10k clones measured 799.7ms for
      deep catalog clones versus 27.3us for `Arc` clones (~29,000x faster).
- [x] **`interfaces.resolve()` catalog deep-clones also fire from the command
      dispatch path.** `service_command_is_supported` and
      `service_command_is_coalescable` each call `self.interfaces.resolve()`
      (`runtime/request.rs:773-779,813-820`) — two full catalog clones per
      `ServiceCommand` request (every slider drag tick that passes the
      throttle, every button command), and `flush_throttled_commands` resolves
      again per flushed command. Already covered mechanically by the §S
      "resolve under the read lock" item; listed here so the orchestrator-path
      call sites get retired with it.
      Completed 2026-07-05 by the direct `InterfaceRegistry::resolve` lookup;
      command support/coalescing checks now clone only the selected contract
      `Arc` and provider record.
- [ ] **Startup is fully serial on the main thread.** Confirmed the H item:
      `discover_modules` scans + parses manifests dir-by-dir
      (`discovery.rs:124-136,209-304`), then `FrontendCatalog::from_modules`
      compiles every frontend module one at a time (`catalog.rs:45-69`),
      then backends spawn. Manifest load, `.mesh` parse, and compile are pure
      per-module — rayon over `module_ids` in `from_modules` is the smallest
      first cut. (Graph load is cached via
      `load_installed_module_graph_cached`; its `clone()` uses at
      `discovery.rs:365` and `backend/spawn.rs:18` are startup-only and fine.)
      Progress 2026-07-05: frontend compilation now runs concurrently through
      Rayon and measured ~1.9x faster on the shipped catalog. Discovery and
      manifest loading remain serial, so the broader startup item stays open.
- [x] **Per-event allocations in `dispatch_wayland`.** Each dispatched event
      allocates the physical surface id String (`runtime/wayland.rs:24`),
      clones the routed target id (`wayland.rs:53`), calls
      `surface_size_changed` per event even when the size cannot have changed
      (`wayland.rs:180`), and wraps every emitted request in its own
      single-element `VecDeque` (`wayland.rs:216-219`). Bounded by the
      32-events-per-frame cap and input coalescing, so this is allocation
      hygiene, not a hot bug — retire together with the §U `Arc<str>`
      surface-id change so ids stop being re-allocated at each layer. Progress
      2026-07-06: `dispatch_wayland` now borrows the physical event surface id
      instead of allocating it per event, clones keyboard focus only for
      keyboard routing, and drains emitted requests as one `VecDeque` instead
      of wrapping each request separately. Target-surface clone and redundant
      size-change calls remain open. Progress 2026-07-10: added a
      single-request drain helper and used it for Wayland global shortcuts and
      popup pointer-leave hides, removing the remaining single-element
      `VecDeque::from([request])` allocations in `dispatch_wayland`. Progress
      2026-07-10: stable-size input events now compare against the component's
      current content input size before calling `surface_size_changed`, so the
      redundant per-event size-change call is skipped unless the routed content
      size actually changed. Rejected experiment 2026-07-10: replacing the
      emitted-request `VecDeque::from(Vec<CoreRequest>)` adapter with direct
      `Vec::drain` looked plausible but measured slower: 74.102ms for the
      `VecDeque` adapter versus 82.505ms for direct vector drain over 1M
      four-request batches (0.9x), so the prototype was reverted. Follow-up
      2026-07-12: `dispatch_wayland` now splits incoming `WindowEvent`s by
      value into `(surface_id, payload)` and routes by borrowed `&str`, so
      the event-owned surface id is reused instead of cloning the routed
      target id for every event. Pointer-leave hide requests still allocate
      only when they need an owned `CoreRequest` surface id. Added payload
      preservation coverage and a release-only benchmark; the local dev-shell
      run measured 12.274ms for the old target-id clone path versus 7.151ms
      for split-by-value over 500k events (1.7x faster for the isolated
      dispatch id step). The listed `dispatch_wayland` allocation sources are
      now addressed; broader public `WindowEvent` surface-id API cleanup
      remains tracked under input normalization.
- [x] Minor idle-loop hygiene in `render_components`: the surface id String
      is cloned for every component before the `wants_render` gate
      (`runtime/render.rs:23`), and `component.id().to_string()` runs per
      rendering component per frame (`render.rs:66`); `reconcile_child_surface
      _requests` rebuilds `requested_keys`/`closing_keys` HashSets and
      re-clones entering-key sets per frame while any popover is open
      (`render.rs:432-499,524-527,669-673`). All small; fold into the v1.23
      interning pass. Progress 2026-07-06: `render_components` now checks
      `wants_render()` before cloning the parent surface id, so idle components
      do not allocate a surface-id `String` on each render pass. The remaining
      per-rendering-component id clone and popover reconciliation sets remain
      open. Progress 2026-07-10: rendering components now reuse the already
      cloned parent `surface_id` as the component/profiling id instead of
      calling `component.id().to_string()` again. A release-only benchmark over
      2M id reads measured 15.359ms for the extra clone versus 1.368ms for the
      borrowed surface id path (11.2x faster). Popover reconciliation set
      churn remains open. Progress 2026-07-10: child-surface reconciliation now
      stores requested child keys in a stack-backed `SmallVec` for the usual
      small-popover case instead of allocating a `HashSet<&str>` each frame.
      A release-only benchmark over 500k three-popover reconciliation
      membership checks measured 39.237ms for the `HashSet` path versus
      372.816us for `SmallVec` (105.2x faster). Closing-key owned set
      construction remains open. Follow-up 2026-07-12: `ShellComponent` now
      exposes a borrowed `set_closing_child_keys_from_slice` path, and child
      reconciliation compares stack-backed closing-key slices against the
      component's existing set before allocating owned strings. The local
      release benchmark measured 81.703ms for owned `HashSet<String>`
      construction versus 23.756ms for borrowed `SmallVec` comparison over
      500k steady-state checks (3.4x faster). The listed idle-loop allocation
      sources are now addressed.

Structure:

- [ ] **`legacy_backend_candidates_from_discovery` is a compat lane.** The
      graph-load failure fallback spawns backends from discovery-time module
      scanning (`backend/spawn.rs:48-59`, `backend/candidates.rs:300+`),
      duplicating the graph-driven candidate logic. Per the
      no-backward-compat rule: decide whether a missing/broken
      `config/module.json` should be a hard startup error (matching the
      manifest migration-diagnostics stance) and delete the legacy lane, or
      document why a degraded-mode boot is a product requirement. Currently it
      is a second candidate-selection implementation that can drift.
- [ ] Healthy/confirmed: the event loop is deadline-driven end to end —
      `next_runtime_sleep` computes exact deadlines from reload checks,
      command throttles, closing surfaces, popover hides, and component ticks
      (`runtime/mod.rs:76-151`) and blocks on Wayland fd + eventfd
      (`mod.rs:254-287`); all four reload checks park for 24 h when the
      inotify watcher is active and wake via `FilesystemChanged`
      (`reload.rs`, `theme.rs`, `mod.rs:391-397`); shell messages are drained
      with a 256 cap and coalesced with correct barrier semantics for
      lifecycle/interface-event ordering (`mod.rs:225-241,425-475`);
      `component_target_for_surface` rebuilds its index lazily on miss only
      (`mod.rs:46-66`); backend event bridges are per-provider Tokio tasks
      that wake the loop via eventfd writes (`backend/spawn.rs:100-241`);
      `flush_wayland` is TRACE-gated (`wayland.rs:225-244`). The remaining
      structural gap is the K phase-split (serial VM phase / parallel paint
      phase), unchanged by this pass.

### Suggested attack order

1. **Pointer-motion + scroll coalescing (J)** — one small diff in
   `dispatch_wayland_events`; divides all per-motion costs by the
   motion-to-frame ratio. Do this first.
2. Fractional-scale partial damage (D, first item) — biggest visible win on
   scaled outputs, bounded scope.
3. Per-node `StyleRuleIndex` rebuild on the build path (E) — turns every
   script-driven rebuild from O(nodes × rules) into O(nodes + rules); tiny
   diff.
4. Per-paint key/hit-test index (B + J) — kills the input-path tree clone,
   the 5-walk hover dispatch, and the per-paint `prune_stale` key sweep with
   one shared structure.
5. `sync_state_from_lua` write log (G) — removes per-handler full-globals
   conversion; helps every interaction.
6. Slider-drag reclassification + narrow-path gating (J) — makes drags cost
   a restyle instead of rebuild+diff overhead.
7. Element-metrics laziness (A) — removes per-paint JSON build/compare/convert.
8. Animation walk gating (F) — free win for the common no-animation surface.
9. Event routing index + payload `Arc` (C) — cheap, unblocks chatty backends.
10. Service-payload dedup + interaction rule-existence gate (K) — two small
    diffs that eliminate steady-state work at poll/hover frequency.
11. Per-surface parallel paint (K) — first threading step; needs the
    phase-split refactor of `render_components` but no new invalidation
    machinery.
12. Component-level render memoization (I) — largest structural win; plan it
    with the v1.18/v1.27 invalidation work since it shares the dependency
    bookkeeping.
13. State snapshot COW + typed expression/declaration values (A/E) — feeds
    the same invalidation work.
14. Paint/script pipelining + tile-parallel raster (K) — after the
    per-surface split proves the phase boundary; pairs naturally with the
    GPU work (v1.25).

---

## 2026-07-13 — Component-level render memoization shipped (section I)

`render_import` (`crates/core/shell/src/shell/component/composition.rs`) now
memoizes each imported/local component instance's built subtree
(`crates/core/shell/src/shell/component/memo.rs`). Entry key/validity:

- props fingerprint (props map + typed `EventHandlerCall`s, structural JSON
  hashing for args),
- the instance's own `ScriptState::mutation_generation` **and** every
  descendant instance's generation (descendants found by hierarchical
  instance-key prefix, so a nested child's state change invalidates every
  enclosing cached subtree),
- active theme `Arc` pointer identity (`refresh_active_theme` swaps the Arc
  only on real theme changes),
- active locale,
- container size the subtree was built against (first build runs pre-layout,
  so entries settle from the second build onward).

Build side effects are made replayable or vetoed via mark counters on
`FrontendSurfaceComponent`: promoted-popover wrappers and error placeholders
inside a cached subtree re-set their per-build presence flags on reuse;
surface-portal visibility writes (`pending_surface_states`) veto caching.
`bind:this` live bindings persist on the shared surface VM, so hits safely
skip re-installation. Tracked service reads accumulate on the `ScriptContext`
and cached nodes carry `service_field_reads`, so service observation and
`NodeServiceFieldDependencies` stay intact across hits. The cache clears in
`reset_render_caches` (theme change, locale change, source reload — the same
sites that clear runtimes).

Coverage: `component_memo.rs` integration tests for unchanged-sibling reuse
(identical pixels), prop-change invalidation with sibling reuse,
descendant-generation invalidation through an enclosing component, and
popover-promotion flag replay on cache hits. Release benchmark
(`memoized_rebuild_beats_full_child_reeval`): 200 full rebuild+paint cycles
of a 12-distinct-child surface measured 212.7ms forced-miss versus 134.5ms
memoized (1.6x end-to-end including the untouched restyle/layout/paint
stages; hits=2400/2400).

Known limits: repeated same-alias instances share one runtime (pre-existing
module-identity limitation), so their alternating prop application bumps the
shared generation and every lookup misses — correct but unaccelerated until
per-occurrence instance identity lands. `render_slot` instances are not yet
memoized. Only public script members are reactive (unchanged contract):
template expressions over private locals were never guaranteed to re-render.

---

## 2026-07-28 — child display-list cache evicts individually

area: retained rendering, promoted child surfaces

The promoted-child display-list cache keeps its 64-entry bound but now evicts
only the least-recently-used entry on a miss at capacity. The previous policy
cleared the entire map, so introducing one new popup could cold-start every
still-active popup even though only one slot was needed. Hits update a monotonic
recency stamp; misses scan at most 64 entries, remove one, and retain all other
lowered command streams.

**Measured.** Release under `nix develop`, five interleaved before/after runs
over 2,000 frames with 48 hot and 48 rotating 25-node popup trees:
flush-all took 118.756–127.112ms versus 30.694–31.272ms with individual LRU
eviction. Median time improved 3.86x, and cold display-list rebuilds fell from
8,000 to 2,048. The benchmark itself requires at least a 1.25x median
improvement and at least a 2x reduction in cold starts. The checked
`child_display_list_lru_speedup` CI baseline is 3.50x with 20% tolerance,
requiring at least 2.80x on other runners.

**Correctness.** The eviction regression fills the production-sized cache,
refreshes one entry, inserts at capacity, and verifies that only the oldest
entry leaves. The shell crate compiles in the Nix development environment; all
13 non-ignored `child_surface` tests pass. The broader shell suite reported 556
passing, 18 failing, and 123 ignored; none of those failures exercises the
64-entry cap or eviction path, so that result is recorded as the current shell
baseline rather than attributed to this checkpoint.

**Aggregate gate run.** `tools/check-performance` remeasured this checkpoint at
4.164x, passing its 2.80x threshold. The aggregate command exited nonzero only
because the existing `shared_theme_revision_cache_speedup` gate measured 3.175x
against its 4.40x threshold; that separate baseline was left unchanged.

---

## 2026-07-28 — shell restyles borrow stable CSS props

area: style resolution, interaction and animation restyles

`StyleResolver` now accepts either owned or borrowed component-prop maps. The
compiler paths that construct temporary prop maps retain owned semantics, while
shell restyles and animation passes borrow the `SurfaceCssProps` map that
already lives for the complete cascade. This removes a full `HashMap<String,
StyleValue>` clone, including every key and value allocation, from each
restyle-resolver setup without changing prop lookup, fingerprinting, or shared
theme-default cache identity.

**Measured.** Release under `nix develop` (rustc/cargo 1.94.0), five
interleaved before/after samples of 50,000 targeted-restyle resolver setups and
one live prop lookup with 32 component props: owned cloning took
120.079–121.414ms versus 42.551–43.847ms borrowed. Medians were 120.455ms and
42.979ms, a 2.80x improvement. The checked
`borrowed_style_props_speedup` baseline is 2.50x with 20% tolerance, requiring
at least 2.00x; the aggregate gate run measured 2.803x and passed.

**Correctness.** Owned and borrowed resolvers have direct fingerprint and
resolved-value parity coverage. `cargo check -p mesh-core-shell` passes; all 30
non-ignored animation-filtered shell tests pass. The restyle-filtered shell
slice reported 26 passing and the same two unrelated interaction failures
already present in the recorded 556/18 shell baseline. The elements suite
reported 197 passing and one unrelated order-sensitive assertion in
`indexed_theme_defaults_reuse_lowered_declarations_per_revision`.

**Aggregate gate run.** Every gate except the previously recorded
`shared_theme_revision_cache_speedup` passed. That unrelated gate measured
3.021x against its existing 4.40x threshold; its baseline was not weakened.

---

## 2026-07-28 — multi-rectangle damage shares one raster session

area: retained display-list replay, sparse damage raster

`FrontendSurfaceComponent::paint_pixel_regions` now clears every physical
damage rectangle and submits the complete region set through one renderer
entrypoint. For disjoint regions, the renderer traverses the selected display
commands once, shares one `PixelCanvasSession`, and replays each command only
for the clips it intersects. The existing single-region path is unchanged.
Physical clips that overlap after fractional scaling retain the old
region-major replay order, but still share the session and profiling reset, so
translucent compositing remains byte-for-byte compatible. Per-frame text,
raster-cache, and command-attribution metrics now come from one reset instead
of merging independently reset samples.

**Measured.** Release under `nix develop` (rustc/cargo 1.94.0) on an AMD Ryzen
7 7840HS. The workload is a retained 512×512 surface with 256 translucent
primitive nodes; each result totals six alternating samples of 250 frames for
the repeated-session control and batched path. Three complete runs measured:

| Disjoint regions | Repeated sessions | One session | Relative |
| --- | --- | --- | --- |
| 1 | 9.737–10.416ms | 9.601–10.172ms | 0.957–1.082x |
| 4 | 38.596–41.601ms | 11.668–11.948ms | 3.308–3.482x |
| 16 | 155.264–159.446ms | 27.524–27.844ms | 5.576–5.793x |

The checked `multi_damage_4_rect_speedup` baseline is 3.30x and
`multi_damage_16_rect_speedup` is 5.55x, both with 15% tolerance (minimums
2.805x and 4.7175x). The ignored release benchmark asserts those thresholds
directly and is also registered in `tools/check-performance`.

**Correctness.** Pixel-parity tests cover disjoint command-major replay,
attributed replay, and overlapping region-major fallback. The complete render
library suite reports 191 passing and 36 ignored; the shell damage-filtered
slice reports 18 passing and one ignored. `cargo check -p mesh-core-render
-p mesh-core-shell` passes under the Nix development environment.

**Aggregate gate run.** The aggregate command could not reach its final
baseline comparison because the unrelated pre-existing
`stable_child_id_reuse_beats_rewriting_slots` benchmark self-asserted at
1.051x against its 1.25x requirement and aborted the script before this new
entry in command order. The focused new benchmark passes both checked
thresholds; the existing baseline was not weakened. The previously recorded
`shared_theme_revision_cache_speedup` aggregate failure also remains open.

Focused gate confirmation after the final formatting pass measured 3.476x for
four regions and 5.662x for sixteen; both direct assertions passed.

---

## 2026-07-30 — compositor configure waiting leaves the shell thread

area: Wayland presentation, shell scheduler

`present_with_damage` and `surface_size` no longer enter the former
`wait_for_surface_configure` poll, whose deadline allowed one unconfigured
surface to occupy the shell thread for up to 500ms. Both paths dispatch only
events already available. Presentation returns the typed `PresentStatus::NotReady`
outcome when the compositor has not configured the surface yet.

The shell keeps damage for the already-painted buffer on its `SurfaceTarget`,
requests a retry, and excludes unconfigured surfaces from ready render work.
The main loop therefore waits on the Wayland connection fd instead of spinning;
after configure arrives, the retained damage is combined with any new damage
and committed. Missing surfaces remain renderable so the first pass can create
and configure them, and hidden surfaces preserve their existing detach/destroy
lifecycle.

**Structural gate.** `unconfigured_surface_returns_typed_not_ready_without_recording_present`
checks the presentation boundary, and
`unconfigured_surface_keeps_pending_frame_until_configure_retry` checks retained
damage, scheduler readiness, and the configured retry. The complete
presentation suite reports 58 passed / 12 ignored. The full shell suite reports
572 passed / 17 failed / 122 ignored; all 17 failures are in the pre-existing
style, shipped-surface, interaction, and debug-snapshot baseline areas, while
the new regression passes. `cargo check -p mesh-core-shell --tests` also passes
under `nix develop` with rustc/cargo 1.94.0.

---

## 2026-07-30 — retained text-measure contexts

area: layout, retained Taffy state

`PerSurfaceLayoutState` now retains text measurement inputs by `NodeId`, and
the retained Taffy measure callback borrows that map directly. Incremental
layout updates keep a clean entry's `Arc<str>` content and font inputs intact;
they replace it only when text content or a measurement-affecting style input
changes. Fresh and structural rebuilds populate the same state, while removing
a structural subtree removes its text entry as well.

This intentionally revisits the 2026-07-04 rejected scratch-map experiment:
that full-style-sync workload was 0.99x. Dirty-node style scoping since then
leaves clean text-context rebuilding as independently measurable work.

**Measured.** Release build (rustc 1.95.0, cargo 1.95.0) on the local
development host. The gate refreshes 512 stable text nodes containing 376-byte
strings for 2,000 passes after an initial retained layout. Rebuilding all text
inputs took 413.843–436.431ms; retaining and refreshing the contexts took
240.291–275.849ms, a 1.58–1.72x improvement. The checked ignored gate
`retained_text_context_reuse_beats_rebuilding_inputs` requires at least 1.25x.

**Verified.** `retained_text_context_keeps_clean_content_and_replaces_changed_content`
proves pointer reuse for clean content and replacement after a content change.
The focused retained-layout suite passes 6 tests (1 release-only benchmark
ignored); the new focused context slice passes 2 tests (1 release-only benchmark
ignored). All three release gate samples passed.

---

## 2026-07-30 — subscriber-proportional service delivery completed

area: service event routing

The shell-side delivery index now owns the complete event hot path. State
updates visit only fallback components, subscribers, and declared cache
consumers; named interface events visit only fallback components and the exact
service/event subscriber list. A per-delivery epoch prevents overlap from
dispatching or caching an update twice, without cloning or normalizing a target
vector per event.

Subscriber lists are normalized once when observation summaries change.
Component indices are appended in order, so rebuild-time `dedup` handles
duplicate update, cache, and named-event declarations without a sort. The
named-event case is correctness-significant: unlike state updates, it has no
epoch pass and previously could dispatch twice if a summary repeated the same
subscription.

**Measured.** Release build under `nix develop` (rustc/cargo 1.94.0), local
development host, three runs. The workload delivers 20,000 audio updates
through 256 components with one audio subscriber. A full component scan took
230.086–238.769ms; indexed delivery took 14.229–18.797ms, a 12.24–16.78x
improvement. The checked ignored gate
`service_delivery_index_beats_full_component_scan_benchmark` requires at least
5x.

**Verified.** The focused index slice passes four correctness tests (one
release-only benchmark ignored), including duplicate update/cache/event
normalization. The cache-warming regression passes separately. All three
release gate samples passed. The broader `service_` slice reports 63 passing,
14 ignored, and the existing
`raw_service_state_update_schedules_repaint_without_proxy_tracking` failure
from the retained-layout baseline; all delivery-index tests pass in that run.

---

## 2026-07-30 — structural-sharing component memo hits completed

area: component composition and memoization

`WidgetNode` now separates immutable authored payload (tag, attributes,
handlers, module identity, and service reads) from live runtime overlays. Both
payload and child topology use copy-on-write `Arc`s, so storing and reading a
component memo shares a clean subtree rather than deep-cloning it twice. Style,
layout, accessibility, interaction, scroll, and identity data remain local to
the live tree; a mutation copies only the branch it changes.

The tree regression proves a child mutation does not affect the cached source
and leaves untouched siblings shared. The component-memo integration regression
proves a real cache hit retains shared authored payload after runtime
finalization. Existing prop, descendant-generation, repeated-alias, loop, slot,
and popover memo regressions remain covered.

**Measured.** Release build under `nix develop` (rustc/cargo 1.94.0), local
development host, three runs of the checked
`cow_widget_tree_clone_beats_legacy_deep_clone` gate. Each run clones twice for
2,000 iterations. The 273-node wide shape took 674.353–686.963ms with the
legacy deep clone versus 245.772–271.893µs with COW (2,526.59–2,776.85x), and
its exclusive retained heap payload fell from 418,323 to 120 bytes. The
97-node deep shape took 211.857–214.085ms versus 256.457–263.581µs
(803.27–826.09x), falling from 147,826 to 120 exclusive bytes. The gate requires
at least 5x in both shapes and at least 10x less exclusive retained payload.

**Verified.** The focused debug component-memo suite passes 8 correctness
tests (3 release benchmarks ignored). Its three release end-to-end gates also
pass: distinct-child memoization 1.4x, repeated aliases 1.16x, and slots 1.2x
against forced misses in this run.

---

## 2026-08-25 — bound decoded asset and rendering cache residency

`working tree` · area: rendering/resource cache budgets

Decoded image, raster, glyph, font, text-layout, glyph-atlas, Skia image and
gradient-shader caches now track resident byte weights in addition to entry
counts. Icon resolution metadata, glyph-map parsing, named-font availability,
intrinsic text measurement, ellipsis shaping, and the last-good glyph fallback
map use the same bounded policy. Font and glyph inputs reject oversized files
or dimensions before rendering; PixelBuffer keeps a process-wide allocation
reservation and per-buffer byte/dimension limits; Wayland SHM retains its
per-buffer, per-surface, and SlotPool byte gates.

No speedup claim is made for this correctness/budget change.

**Verified.** `cargo fmt --all`, `cargo check --workspace`, the full
`mesh-core-render` library suite (250 passed, 36 ignored), and the full
`mesh-core-icon` library suite (31 passed, 3 ignored) passed. Focused
PixelBuffer, glyph, text, painter, layout-cache, icon, and SHM slices passed.
The broad `mesh-core-elements` and `mesh-core-presentation` suites report
unrelated failures in unchanged tests (10 and 2 tests respectively); those
failures are recorded in the implementation handoff.

## 2026-09-02 — serialize settings/profile CAS and move shell durable writes

Settings and profile revision-checked replacements now use a stable
`.mesh-control-plane.lock` advisory lock around the on-disk read/check/write
boundary, with checked revision increments that reject exhaustion rather than
wrapping. CLI profile and settings mutations route through those CAS methods.
Shell control-plane, profile node, provider, and module-enable writes run on a
worker and publish their live completion only after the durable write is
acknowledged; backend provider handoff persistence uses the same worker path.

No performance measurement was run and no speedup claim is made. Verification
included `cargo fmt --all`, `nix develop -c cargo check -p mesh-core-shell
-p mesh-tools-cli`, all 55 `mesh-core-config` library tests, focused profile
CAS tests, focused shell settings/theme/locale tests, and backend persistence
tests. The full 952-test shell library run completed with 774 passed, 47
failed, and 131 ignored; its failures were unrelated geometry/rendering,
fixture, and retained-layout tests. The two focused navigation geometry tests
also fail independently with existing anchor mismatches.

## 2026-09-03 — generation-cached debug snapshot publication

area: shell debug telemetry publication

The shell now keys the serialized debug service payload by shell-owned state,
module-graph, interface, frontend-catalog, resource, settings, theme, locale,
and diagnostics generations. Unchanged non-profiling frames reuse the payload
without rebuilding or publishing it. Profiling keeps a bounded 100ms
publication cadence, and state changes invalidate the cache at lifecycle,
surface, request, resource, component, and diagnostic boundaries. A release
benchmark covers both cache behavior and serialized payload size across the
requested graph shapes.

**Measured.** Machine: Linux 6.12.93 x86_64, Intel Core i5-6200U (2 cores / 4
threads); `nix develop`; rustc/cargo 1.94.0. Gate:
`debug_snapshot_generation_cache_release_benchmark`, with
`--release --features allocation-profiling`, `CARGO_PROFILE_RELEASE_LTO=off`,
and `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16`. The gate runs 24 workload shapes
(16/128/512 modules × 4/32 surfaces × 0/100 diagnostics × profiling off/on),
with 1,000 repeated frames for forced-rebuild publication and 1,000 repeated
frames for steady-generation publication per shape. Ranges below are the
minimum and maximum across those shapes; p50/p95 are the per-shape sample
percentiles.

| Measurement | Forced rebuild/publication | Generation cache |
| --- | ---: | ---: |
| p50 frame time | 2,749,031–93,685,204 ns | 496–592 ns |
| p95 frame time | 3,017,630–112,437,903 ns | 504–824 ns |
| Speedup range | — | 4,998.2–167,894.6x |
| Serialized payload | — | 21,766–564,525 bytes |
| Snapshot rebuilds | 1,000/shape | 1/shape |
| Publications | 1,000/shape | 1/shape |
| Allocations | 4,721,568–159,251,553 | 0 |
| Allocated bytes | 361,442,058–12,922,522,912 | 0 |

At the largest shape (512 modules, 32 surfaces, 100 diagnostics, profiling
on), p50/p95 fell from 93,685,204/112,437,903 ns to 558/566 ns, allocations
from 159,251,553 to 0, and allocated bytes from 12,922,522,912 to 0; rebuilds
and publications fell from 1,000 to 1. The focused publisher tests also pass,
including the 110ms profiling-cadence case. The repository-default thin-LTO
release build was stopped after more than 15 minutes before benchmark
execution; the LTO-disabled release profile above is the completed, recorded
measurement fallback.

**Verified.** `cargo fmt --all -- --check`, `git diff --check`,
`nix develop -c cargo check --workspace`, the three focused publisher tests,
and the allocation-enabled release gate passed. The full shell library suite
reported 779 passed, 47 unrelated baseline failures, and 132 ignored; the
failures remain in existing rendering, interaction, fixture, lifecycle, and
profiling tests (including the legacy `mesh.surfaceLayout` fixture).

## 2026-09-03 — coherent diagnostics snapshot publication

area: diagnostics health/history/debug publication

`Diagnostics::snapshot` now takes one state lock, clones and sorts the issue
history once, and derives active issues and health from that immutable view.
The collector builds module aggregates from those per-instance snapshots, and
shell debug publication reuses one collector snapshot for health and issue
payloads instead of collecting diagnostics twice.

**Measured.** Machine: Linux 6.12.93 x86_64, Intel Core i5-6200U (2 cores / 4
threads); `nix develop`; rustc/cargo 1.94.0; repository-default `--release`
profile (thin LTO, one codegen unit). The benchmark ran 100 repeated snapshot
operations for each workload: 128 modules × 4 instances, with 0, 10, or 100
retained issues per instance. The legacy column models the former collector's
three per-instance lock acquisitions (health, history, and active history);
the snapshot column takes one lock and one issue-code sort per instance.

| Issues/instance | Legacy p50/p95 ns | Snapshot p50/p95 ns | Locks/100 operations | Allocations | Allocated bytes | Payload bytes |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | 473,056 / 898,928 | 409,962 / 497,839 | 153,600 / 51,200 | 117,301 / 117,401 | 8,805,600 / 8,860,000 | 48,927 |
| 10 | 20,350,866 / 29,340,088 | 20,099,855 / 23,701,751 | 153,600 / 51,200 | 7,707,701 / 7,759,001 | 397,122,400 / 584,773,600 | 4,002,623 |
| 100 | 208,554,743 / 247,797,441 | 168,812,011 / 195,522,694 | 153,600 / 51,200 | 72,373,301 / 72,578,201 | 3,900,088,800 / 5,477,922,400 | 39,773,663 |

Values in paired columns are legacy / snapshot. Across the three workloads,
p50 improved 1.01–1.24x and p95 improved 1.02–1.81x; lock acquisitions fell
from 153,600 to 51,200 for every shape, and the serialized payloads were
byte-for-byte equal. The owned `active_issues` compatibility field means this
snapshot representation allocates slightly more in the measured shapes:
117,301–72,373,301 to 117,401–72,578,201 allocations and
8,805,600–3,900,088,800 to 8,860,000–5,477,922,400 allocated bytes. Those
allocation results are recorded rather than hidden behind a gate.

Gate: `diagnostics_snapshot_release_benchmark`, run with
`nix develop -c cargo test -p mesh-core-diagnostics --release --
diagnostics_snapshot_release_benchmark --ignored --nocapture`.

The focused coherent-snapshot test and shell debug publication tests passed.
The full shell library suite reported 779 passed, 47 unrelated baseline
failures, and 132 ignored; those failures remain in existing rendering,
interaction, fixture, lifecycle, and profiling tests.

## 2026-09-03 — benchmark settings schema validation

`working tree` · area: settings schema validation

Added the ignored release-only gate
`settings_schema_validation_release_benchmark` to the settings unit-test
module. It exercises the public transactional schema replacement path over the
required 1/32/256 namespace × 8/32/128 declared-field matrix. Each synthetic
namespace uses a mixed schema of booleans, bounded integers, enums, string
arrays, bounded numbers, strings, and nested objects. The settings document has
one valid value for every declared field. The gate performs three warmup
replacements and 30 measured replacements per shape, and reports fixture
schema/settings bytes, latency, allocation count, allocated bytes, and tracked
live retained bytes. A thread-local test allocator keeps counters isolated from
other unit tests.

**Measured.** Machine: Linux 6.12.93 x86_64, Intel Core i5-6200U (2 cores / 4
threads); `nix develop`; rustc/cargo 1.94.0; repository-default optimized
release profile (thin LTO, one codegen unit). Gate command:
`nix develop -c cargo test -p mesh-core-config --release --
settings_schema_validation_release_benchmark --ignored --nocapture`. Each row
below reports the minimum–maximum median and p95 from three complete gate runs;
allocation values are stable for all 30 samples and all three runs.

| Namespaces × fields | Schema bytes | Settings bytes | Median ns | p95 ns | Allocations | Allocated bytes | Retained bytes |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 × 8 | 574 | 237 | 111,726–124,982 | 140,564–176,760 | 426 | 49,973 | 25,788 |
| 1 × 32 | 2,115 | 839 | 375,690–446,080 | 416,921–582,650 | 1,314 | 159,677 | 93,182 |
| 1 × 128 | 8,303 | 3,271 | 1,440,461–1,696,985 | 1,485,872–3,334,967 | 4,866 | 597,386 | 362,020 |
| 32 × 8 | 18,337 | 6,995 | 2,925,749–3,254,377 | 3,172,816–3,918,615 | 10,149 | 1,202,382 | 750,508 |
| 32 × 32 | 67,649 | 26,259 | 12,289,193–14,022,618 | 13,026,731–20,390,894 | 38,565 | 4,712,910 | 2,907,116 |
| 32 × 128 | 265,665 | 104,083 | 56,103,052–60,919,406 | 62,593,335–65,524,311 | 152,229 | 18,719,598 | 11,509,932 |
| 256 × 8 | 146,689 | 55,827 | 27,233,236–27,363,239 | 29,876,185–36,242,652 | 80,446 | 9,562,534 | 6,006,180 |
| 256 × 32 | 541,185 | 209,939 | 118,446,208–124,054,311 | 132,070,773–149,376,242 | 307,774 | 37,646,758 | 23,259,044 |
| 256 × 128 | 2,125,313 | 832,531 | 499,894,319–519,039,295 | 550,854,113–597,393,335 | 1,217,086 | 149,700,262 | 92,081,572 |

No before/after comparison or optimization is claimed; this establishes the
current validation baseline before considering borrowed schema maps, reusable
paths, or output reservation. The first harness revision incorrectly reset
live-byte accounting for each replacement and reported zero retained bytes; it
was corrected before the three final runs above, and those preliminary numbers
are not used.

## 2026-09-03 — capability activation grant materialization

area: activation-time capability-set cloning

Added the ignored release-only gate
`capability_activation_release_benchmark` to the capability foundation test
module. It follows the current activation boundary: each restart resolves a
fresh effective-grant map for 500 modules, then materializes the runtime
`CapabilitySet` for four distinct active root instances. Every module declares
10 catalog capabilities (five required and five optional), and all ten are
approved. The fixture and the final activation snapshot remain live while the
allocator records per-restart activity, so retained bytes report the activation
snapshot above the fixture baseline.

**Measured.** Machine: Linux 6.12.93 x86_64, 4 logical CPUs; rustc/cargo
1.95.0; repository-default optimized release profile (thin LTO, one codegen
unit). Gate command:
`cargo test -p mesh-core-capability --release --
capability_activation_release_benchmark --ignored --nocapture`. Each gate run
uses three warmups and 50 measured restart cycles; the ranges below span three
complete gate runs.

| Measurement | Run 1 | Run 2 | Run 3 | Three-run range |
| --- | ---: | ---: | ---: | ---: |
| Latency min–max ns | 3,625,588–6,759,164 | 3,633,419–4,362,411 | 3,660,816–5,145,725 | 3,625,588–6,759,164 |
| Latency median ns | 3,684,253 | 3,681,029 | 4,791,732 | 3,681,029–4,791,732 |
| Latency p95 ns | 4,366,496 | 4,133,607 | 5,056,627 | 4,133,607–5,056,627 |
| Allocations/restart | 17,546 | 17,546 | 17,546 | 17,546 |
| Allocated bytes/restart | 820,456 | 820,456 | 820,456 | 820,456 |
| Retained activation bytes | 735,456 | 735,456 | 735,456 | 735,456 |

The fixture retained 517,580 bytes, and the final activation retained the same
735,456-byte activation delta in every run. No before/after comparison or
optimization is claimed; this records the current capability-resolution and
runtime grant-copying baseline before considering shared immutable resolved
grants.

## 2026-09-05 — retained-render allocation-profiler workload

area: retained rendering and allocation profiling

Added `allocation_profiler_retained_render_overhead` to the shell's
allocation-profiler performance gate and registered it in
`tools/check-performance`. The workload builds a 1,026-node retained display
tree (five groups with 204 items each), runs 12 warmup and 120 measured frames,
and changes one group transform every sixth frame. Each frame updates the
retained display list, selects minimal-damage paint commands, clears damage, and
replays the selected commands. Five samples interleave normal profiling with a
tracking-suspended control, keeping the real render and paint work identical.

**Measured.** Linux 6.12.93 x86_64, 4 logical CPUs; `nix develop`; rustc/cargo
1.94.0; optimized release with LTO disabled and 16 codegen units because the
repository-default thin-LTO shell test build did not finish within 17 minutes.
The gate command was
`nix develop -c env CARGO_PROFILE_RELEASE_LTO=off
CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo test -p mesh-core-shell
--features allocation-profiling --release --
allocation_profiler_retained_render_overhead --ignored --nocapture`. The
ranges below span three complete runs; each run contains five interleaved
tracked/control samples.

| Measurement | Run 1 | Run 2 | Run 3 | Three-run range |
| --- | ---: | ---: | ---: | ---: |
| Tracked frame-loop ns | 359,487,565–378,735,110 | 361,258,662–370,259,040 | 352,072,692–380,220,570 | 352,072,692–380,220,570 |
| Tracking-suspended frame-loop ns | 353,002,744–375,372,870 | 352,758,460–380,869,722 | 350,732,369–387,721,775 | 350,732,369–387,721,775 |
| Tracked median ns | 360,972,153 | 363,627,102 | 363,817,555 | 360,972,153–363,817,555 |
| Tracking-suspended median ns | 353,532,542 | 355,180,534 | 356,319,275 | 353,532,542–356,319,275 |
| Overhead ratio | 1.018x | 1.027x | 1.009x | 1.009–1.027x |
| Tracked allocations/120 frames | 87,460 | 87,460 | 87,460 | 87,460 |
| Tracked allocated bytes/120 frames | 69,864,360 | 69,864,360 | 69,864,360 | 69,864,360 |

The gate reports the median overhead ratio and requires it to remain below
4.0x; the configured `allocation_profiler_retained_render_overhead` baseline
is 1.10x with 25% tolerance. The retained workload rebuilt 5,120 entries over
20 dirty frames, retained 100 clean frames, and selected 4,120 paint commands.
The existing direct 64-byte allocator gate also passed at 1.307x. The aggregate
`tools/check-performance` run could not reach this new gate because the
pre-existing `stable_child_id_reuse_beats_rewriting_slots` gate stopped the
sequence at 1.023x against its 1.25x direct requirement; the focused new gate
passed independently.


## 2026-09-21 — semantic capture after retained diff and shared display fingerprints

`working tree` · area: frame finalization, semantic snapshots, retained rendering

Completes the three remaining render-pipeline backlog items. `finalize_tree`
prepares live annotations and layout; the paint boundary samples animation,
refreshes affected semantics/selection, runs the authoritative retained diff,
then publishes `FrameSnapshot::capture_dirty`. Insert/remove/reorder frames use
full capture, and the existing visibility/reference fallback remains in place.
Snapshots now contain sampled animation styles and geometry. This supersedes
the earlier entry's **Not done — `FrameSnapshot::capture_dirty`** status without
changing that historical record.

Retained updates distinguish subtree roots from individual annotation changes
and normalized ancestors. Focus/hover without selector dependencies therefore
still reaches semantic capture without promoting an ancestor's entire subtree.
Accessibility normalization uses the previous frame's indexed paths and cached
child text; inherited visibility/disabled changes include descendants, and
restyled subtrees are explicitly included. Full normalization remains the
structural/broad fallback. Runtime string projection skips unchanged ordinary
retained nodes; mutable controls and shortcut/promotion candidates remain
conservative. Selection projection is retained across unchanged frames, clears
the old target on move/removal, and refreshes its origin after animation.
Geometry and overflow traversal are still required; this is not a claim that
all frame work is proportional only to dirty nodes.

Display entry signatures consume the retained `RenderObjectFingerprint` paint
inputs through a lookup, including sparse batch-index collection. Missing
fingerprints or stale resource revisions reconstruct paint inputs. Callers
without retained fingerprints construct paint inputs once per selected node,
rather than once per primitive slot.

**Measured.** Local AMD Ryzen 7 7840HS, x86_64 Linux, release profile built in
`nix develop`; three paired samples per workload. These are isolated stage
comparisons, not end-to-end shell frame timings; concurrent build/desktop load
contributed to the ranges. No speed threshold gate was added.

- `dirty_semantic_finalization_benchmark`: 1,025 nodes (one column, 1,024 text
  leaves), 100 frames changing one leaf's focus. Full normalization plus full
  capture: **270.829–322.552 ms**; scoped normalization plus dirty capture:
  **12.746–15.680 ms**. Paired ratios: **18.7–24.5x**.
- `shared_retained_display_fingerprint_benchmark`: the same 1,025-node shape,
  100 display-entry collections with precomputed retained fingerprints.
  Fresh per-node paint inputs: **43.060–92.610 ms**; shared retained inputs:
  **19.058–39.040 ms**. Paired ratios: **2.26–2.37x**. Retained fingerprint
  construction is outside both collection timings because the shell already
  performs that authoritative pass.

**Validation.** Added differential coverage for inherited semantic policy,
child-derived names, restyled descendants, structural fallback, exact-node
retained updates with geometry propagation, reused/stale-resource display
fingerprints, and complete snapshots across focus/hover/checked/selection
changes without state selectors. The animation regression also checks captured
styles/layout against the sampled live tree. New and augmented tests pass.
`cargo check -p mesh-core-shell` and `git diff --check` pass.

Full debug suites: elements **268 passed / 10 failed**, renderer **257 passed /
0 failed**, shell **806 passed / 32 failed**. A detached checkout of unchanged
`1e734133` reproduced the identical ten elements fixture failures and 32 shell
failures (267 and 804 passing respectively); renderer passed 256 tests there.
An initial renderer run hit an icon-worker assertion followed by poisoned-lock
failures; the full rerun passed. During implementation, recording full-build
annotation candidates as exact dirty nodes regressed two narrow-service scope
checks; restricting that tracking to retained annotation restored the baseline.
The temporary baseline checkout was removed and test-written font settings
were restored to their initial contents.

## 2026-09-30 — checkpoint waves 1–3; live hover follow-up and wave 4 design

`1b7c3158` `e930668f` `9087b71b` `84128e0c` `1253ce1d` · area: profiling,
scroll/animation, compositor blur, retained scroll coordinates

Committed the original mixed tree on main: session profiling tools;
hover/focus fixes, navigation profiling fixes, and waves 1–2; compositor blur;
planning/measurement records; local settings and tool permissions. The shell
changes share files and retained-state dependencies, so the hover/focus and
scroll fixes remain together. No push was performed.

**Live follow-up.** Hyprland, the existing 2880×1800 output at scale 1, current
`profiling` build (release optimization plus symbols), stage profiler enabled,
`perf record -e cpu-clock -F 499 --call-graph dwarf,16384`. Capture
`profiles/session/20260930-181254`, report alongside it. An automated sweep
moved the pointer across the bar twice at y=78 for approximately 20 seconds
(120 positions, 166 ms between moves), restoring its prior position afterward.
The full capture includes startup/idle and concurrent desktop use; its activity
classifier assigns 233 bar input events to six hover windows totaling 4.66 s,
with 110 renders. Single diagnostic capture, not a repeated A/B benchmark:
hover CPU 14% of one core (shell thread 13.1%), mean render 5.190 ms, mean paint
0.565 ms. Across all 3,208 CPU samples, symbolized stacks contain no `blur`,
`SkImageFilter`, or `apply_backdrop` symbol. This supports disappearance of the
client blur hotspot; it does not establish a matched 20% before/after saving.
The earlier `20260930-180735` attempt captured mostly idle because the old
Hyprland pointer dispatcher syntax failed; excluded from the hover assessment.
Perf's final symbol collection took minutes; reports were regenerated after
it completed, avoiding a misleading intermediate zero-sample report.

Screenshots of the running bar were inspected: rounded corners have no obvious
rectangular halo. The dark wallpaper makes blur strength inconclusive by eye;
the live backend reports `ext_background_effect_manager_v1` blur capability.
The ordinary release shell was restored after capture. Stale, unlistened IPC
sockets left by termination were removed before each restart.

**Wave 4 started.** The pending scroll-coordinate design links from the existing
backlog item and covers offset-specific dirt, retained coordinate scopes,
signed content bounds, replay-time viewport culling, scope-balanced selection,
and shared damage/blur geometry. Raster shifting remains dependent work; item
14 is still open. Added
`retained_scroll_reveals_content_and_matches_fresh_full_paint`: newly exposed
children, nested overflow, fixed descendants, fractional offsets at scales
1 and 1.25, reverse scrolling, and a simultaneous material update compare
partial retained replay against freshly built full paint.

**Verified.** Renderer 261 passed / 0 failed / 36 ignored; presentation suite
passes; animation crate 40 passed. Focused shell scroll suite: 23 passed /
5 failed / 3 ignored. Shell animation group: 26 passed / 4 failed / 1 ignored;
the new scheduling, annotation, and diagnostic tests pass. Failures concern
older retained-scope, scroll-into-view, native fallback, and volume-command
fixtures; no production code was changed in this follow-up. Existing earlier
records document shell baseline failures; no fresh baseline comparison was
performed here. New test rustfmt and `git diff --check` pass. Workspace-wide
rustfmt check reports pre-existing formatting differences outside this work.

## 2026-09-30 — wave 4 item 14: retained scroll content coordinates

Offset dirt is distinct from layout/extents. Eligible translation-only scroll
content retains immutable descendant commands and content-space entry inputs;
one balanced canvas translation sits under the anchored affine/rounded viewport
clip. Owner background, border and scrollbars remain outside the scope. All
visible content is retained, including offscreen rows, and culled during replay.
Frame plans expose scope geometry; moving it advances generation and damages
the old/new anchored viewports. Material, layout, clip, resource and admission
changes keep conservative invalidation. Entry damage inside scopes is deliberately
viewport-wide, not a guessed unsigned content-space rectangle.

Admission rejects scale/rotation, fixed descendants, opacity/blend/filter and
backdrop dependencies. Nested scrollers retain existing baked inner geometry
inside the outer scope; changing an inner offset rebuilds its content. The
general Section 12 transform/clip item remains open. The single-command
AnyRender proof explicitly defers content without its enclosing scope instead
of claiming incorrect surface-space encoding. Scope admission transitions and
rounded viewport clips were corrected before final validation.

**Measured:** `cargo test -p mesh-core-shell --release settings_scroll_frame_gate
-- --ignored --nocapture`, desktop in use, stage profiling disabled. Baseline
detached worktree `69705c95` (production code identical to checkpoint `1253ce1d`),
with only the same diagnostic counter printing added. Three alternating runs
per side, no concurrent builds. Workload: 920×900 shipped Settings Appearance,
240 entries in each resource catalog (bounded rendered lists), 60 two-finger
4px frames plus 30 momentum frames at 16ms intervals. Both sides: 90 paints for
90 frames, no restyle after the first.

| Metric | Checkpoint | Content coordinates |
| --- | --- | --- |
| Frame p50 | 4.714–5.070 ms | 4.154–4.519 ms |
| Frame p90 | 6.918–7.113 ms | 6.423–6.502 ms |
| Entry rebuilds / 90 frames | 24,714–25,019 | 0 |
| Command rebuilds / 90 frames | 4,526 | 704 |
| Final retained commands / nodes | 112 / 97 | 182 / 165 |
| Peak process RSS (`RUSAGE_CHILDREN`) | 65,288–66,232 KiB | 65,204–66,116 KiB |

These are complete-frame timings, not isolated paint/update attribution. The
memory ranges overlap; retaining more offscreen commands is observable but
these process measurements do not isolate their byte cost. Earlier exploratory
runs while builds were active ranged from 3.1 to 4.2ms and are excluded. The
historical 8.2–8.4ms wave-2 measurement is not a matched baseline for this run.
Raster work still paints visible glyphs; no raster-cache speedup is claimed.

**Checked structural gate:** `scroll_scope_reuses_offscreen_content_commands_and_entries`
retains 40 rows and proves unchanged descendant command `Arc`s and entry maps
across forward, reverse and fractional offsets, zero entry reconstruction,
three rebuilt wrapper/owner commands, and immutable old frame-plan geometry.
Pixel regressions compare partial retained replay with freshly built full paint
at scales 1, 1.25 and 2, newly exposed text, rounded clipping, nested scrolling
and scrollbar painting, material edits, admission removal/restoration and
viewport/extent changes. Complex fixed/nested fallback regression also passes.

**Validation:** renderer serial suite 264 passed, 0 failed, 36 ignored. A prior
parallel attempt hit the existing icon-worker assertion and poisoned locks;
serial reruns pass. Focused shell scroll suite: 23 passed, 5 failed, 3 ignored;
same five fixture failures recorded in the checkpoint follow-up (scope
fingerprinting, scroll-into-view, native fallback, volume command expectations).
Rustfmt on touched Rust files and `git diff --check` pass. Item 14 leaves the
backlog; its completed design is replaced by the pending item-15 raster contract.
The pre-existing settings revision-only change (137 → 146) is preserved separately.

## 2026-09-30 — wave 4 item 15 started: pixel shifting contract

`9558a889` checkpoints item 14 before cache work. Added an overlap-safe integral
device-pixel shift for standalone content rasters: rows move in the safe vertical
order with `copy_within`, newly exposed pixels clear to transparent, and at most
two disjoint strips need repainting. Empty/zero shifts do nothing; viewport-sized
or extreme signed displacements clear and expose the entire raster. Backing
storage never moves. This helper is not wired into production painting yet.

Independent byte/coverage oracle exhausts 0–7px widths, 0–5px heights, signed
horizontal shifts −9…9 and vertical shifts −7…7 plus both i32 extremes. Every
destination pixel is checked against the original raster, with exactly one
strip covering each newly exposed pixel and none covering retained pixels.
Text regression shifts a 112×64 transparent viewport containing 20 rows through
forward/reverse/large integral shifts, repairs only exposed strips, and compares
against fresh full paint at scales 1, 1.25 and 2. Both tests pass.

No cache-hit or performance saving is claimed. The bounded cache, content/resource
identity, rounded-mask-at-composition rule, partial-damage validity, eviction,
profiling parity and representative A/B measurement remain in the existing
backlog item and its pending design. Wave 5 remains lower-priority dependent
workflow, beginning with its partial-repaint blur pixel test rather than a cache.

Final renderer serial suite: 266 passed, 0 failed, 36 ignored. Touched files
pass rustfmt and `git diff --check`. The existing local settings revision-only
change is checkpointed in a separate chore commit; no preference values change.

## 2026-10-10 — hover-intent workload: script tasks and typed shell calls

New gate: `navigation_hover_profile` (release, ignored, in
`real_surfaces/navigation_profile.rs`). It runs a 1920-wide navigation bar,
25 cycles over its 4 popover triggers, 400 steps in all. Each trigger step is:
pointer move onto the trigger (the popover opens), bar `PointerLeave` (the
close bridge is scheduled), pointer move into the promoted popup (cancel), and
popup `PointerLeave`. Each step is one input followed by the frame the shell
would paint. It reports step (input + frame) and input-dispatch percentiles,
plus `mesh.events.publish` calls drained (a test-only counter).

Baseline: detached worktree at `7614977e` with only the bench and the counter
added. Five runs per side, nothing else compiling. Both sides end with 4
popovers still open, from the known popup-leave defect (see the October log).

| Metric | `7614977e` | Tasks + typed shell calls |
| --- | --- | --- |
| Publishes per run (per popover open) | 454 (4.54) | 0 |
| Step p50 | 1.775–1.960 ms | 1.793–1.922 ms |
| Step p90 | 2.225–3.763 ms | 2.623–3.786 ms |
| Dispatch p50 | 0.160–0.190 ms | 0.171–0.179 ms |
| Dispatch p90 | 0.323–0.393 ms | 0.347–0.378 ms |

The removed publishes do not show in time on this workload; paint dominates
each step. An intermediate version, where the theme and language triggers
called `cancelPendingClose()` through `bind:this` on every cancel, measured
dispatch p50 at 0.188–0.205 ms over five runs. Each such call resyncs the
popover's state. It now crosses only while the popover has a close pending.

Microbenchmark `typed_shell_call_beats_publish_path` (release, ignored,
`shell/service.rs`) compares 20,000 handler calls that each queue one shell
request, followed by drain and lowering to a `CoreRequest`. The typed side
calls `mesh.shell.toggle_surface`. The publish side publishes
`shell.toggle-debug-overlay`, the cheapest remaining `shell.*` channel. Over
five runs, publish took 138.7–142.7 ms and typed 123.4–130.4 ms, a 1.08–1.14×
ratio. Most of each ~6.5 µs is the handler call itself.

## 2026-10-10 — `navigation_hover_profile` after the popup-leave fix

Release, `navigation_hover_profile`, the same 25 cycles × 4 triggers as the
previous entry. Five runs:

| Metric | Tasks + typed shell calls (prior entry) | Popup leave fixed |
| --- | --- | --- |
| Step p50 | 1.793–1.922 ms | 2.103–2.121 ms |
| Step p90 | 2.623–3.786 ms | 4.021–4.048 ms |
| Dispatch p50 | 0.171–0.179 ms | 0.211–0.217 ms |
| Popovers open at the end | 4 | 0 |

The workloads are not the same. Before the fix, the popup's `PointerLeave`
dispatched nothing, so no close bridge was scheduled and no popover ever
closed. Now every cycle runs the popup's leave handlers, a `task.delay`
bridge, and the close and its animation frames. The extra time is that
work. It is not a cost added to the old path: the eligibility walk change is two
flag reads per visited node. The bench now asserts that every popover closes.

## 2026-10-11 — `navigation_hover_profile` with one hover intent

Release, `navigation_hover_profile`, same workload (25 cycles × 4 triggers).
Five runs each.

| Metric | Popup leave fixed (2026-10-10) | One hover intent |
| --- | --- | --- |
| Step p50 | 2.103–2.121 ms | 1.927–2.042 ms |
| Step p90 | 4.021–4.048 ms | 3.196–3.668 ms |
| Dispatch p50 | 0.211–0.217 ms | 0.205–0.217 ms |
| Popovers open at the end | 0 | 0 |

Each popup leave used to schedule two timers (the popover's and, through
`PopoverLeave`, the trigger's) and resync across `bind:this` on every cancel.
Now it schedules one. Dispatch is within noise; the step gain comes from the
frames that no longer run the popover-side close.

## 2026-10-11 — D1 prototype: binding patches on the navigation bar

Release, `navigation_frame_cost_profile` (1920-wide bar, 60 frames per loop),
`MESH_TEMPLATE_PATCHING` off vs on, interleaved, five runs each:

| Loop | Off | On |
| --- | --- | --- |
| Audio poll (read) | 4.033–4.431 ms | 2.212–2.322 ms |
| Pointer move | 0.790–0.878 ms | 0.806–1.052 ms |
| Paint only | 0.315–0.331 ms | 0.320–0.368 ms |
| Render hooks alone | 0.509–0.541 ms | 0.559–0.618 ms |

Audio-poll stages with patching on, one run: no `tree_build` (1.99 ms per
frame off), `style_restyle` 0.200 ms (1.81 off), `layout` 0.245 ms (0.11 off;
the patched text relayouts). About 1.5 ms per frame remains outside the frame
stages: render hooks, the patch's expression evaluation, and service delivery.

`navigation_hover_profile`, three runs each: step p50 1.97–2.01 ms off and
1.88–1.98 ms on, dispatch p50 0.245–0.260 ms off and 0.195–0.258 ms on.
Within noise: hover frames are interaction restyles, not script writes.

Pointer move and render hooks overlap between modes; no regression is claimed
or ruled out at this sample size.


## 2026-10-13 — D1: binding patches enabled by default

`working tree` · area: shell template updates and profiling

Removed the `MESH_TEMPLATE_PATCHING=1` opt-in. Handler and render-hook writes
whose readers are covered by recorded element bindings now use the existing
in-place patch path. Profiling snapshots report `patched_node_count`, so a
patched update is distinguishable from a narrow rebuild. Direct service-field
reads, structural conditions, loops, component props, and component-function
calls retain the template-evaluation fallback. The component contract and
syntax guide describe the boundary; D1's remaining work stays in the backlog.

**Measured.** Same workstation, release, `navigation_frame_cost_profile`,
1920-wide navigation bar, 108 nodes, 60 events per loop, compositor-region
backdrop policy. Three alternating before/after runs, desktop in use, no
compilation running. Before: the previous release executable with
`MESH_TEMPLATE_PATCHING=0`; after: the rebuilt default-path executable with
no opt-in. Per-event ranges:

| Loop | Before | Default patches |
| --- | --- | --- |
| Audio poll (read) | 4.450–4.652 ms | 2.302–3.112 ms |
| Pointer move | 0.795–0.911 ms | 0.758–1.072 ms |
| Paint only | 0.307–0.358 ms | 0.308–0.542 ms |
| Render hooks alone | 0.458–0.508 ms | 0.497–0.585 ms |

The first after run was slower across every loop; these ranges retain it.
Only the audio-update improvement is supported by separated ranges. No
relative timing gate was added: the structural regression
`template_patching_applies_a_bound_write_without_a_rebuild` asserts patched
nodes, no narrow rebuild, sparse damage, and equality with rebuilt pixels.

**Validated.** Release binding-patch regressions pass (3/3), including class
changes that alter width/background, accessibility labels, and pixel equality
with a rebuild at a fixed surface extent. The first version of that test used
a content-sized root and compared paints across different measured extents;
fixing the root extent made the comparison valid. The unpatchable-function
fallback and backend churn profiling regressions pass (2/2); the latter reports
seven patched nodes and no rebuild. The serial shell suite before the final
test-fixture adjustment matched the previous executable exactly: 846 passed,
29 failed, with the new regression excluded. Rustfmt on all touched Rust files
and `git diff --check` pass. Pending design notes remain linked from the backlog.

**Final suite.** The final serial release shell run completed with 847 passed,
29 failed, and 132 ignored. Its failure names exactly match the previous
executable's serial baseline (846 passed, 29 failed); the added regression
accounts for the extra pass. No new failures.


## 2026-10-13 — D1: service fields, keyed rows, and template function patches

`working tree` · area: scripting dependencies, frontend bindings, shell updates

Service expressions record field reads per evaluation scope, including reads
inside lexical helpers and keyed iterations. A proxy's lifetime read cache hid
later expressions' dependencies; deduplication now belongs to the active read
sink. Unchanged compound globals no longer appear as public writes. The compiler
records structural, component-prop, unkeyed-body, and pre-bound-handler consumers
so a property binding cannot accidentally cover a structural use of the same
source. Keyed property bindings retain their iteration locals; collection/key
changes still reconcile. Calls conservatively invalidate on public writes.

Service updates and render-hook writes patch together. Dependency indexes rebuild
only when the read set changes. Expression failures roll back the entire patch;
failed-evaluation reads remain tracked, and recovery requires a complete template
evaluation before either property patches or selective builds resume. The
receiving-service example now derives presentation in expressions and lexical
helpers without a render hook. Shipped-module `render()` migration remains open.

**Measured.** Local AMD Ryzen 7 7840HS, x86_64 Linux, release in `nix develop`,
desktop in use, no concurrent builds during the final measurements. Saved
pre-session release executable versus the final rebuilt executable, three
alternating paired samples. `affected_template_eval_beats_full_rebuild` runs
100 one-field updates over a column with 1,024 static text rows, a service-bound
text, and a hook-label text. Both variants also time the same full-template
control and compare final pixels. The historical benchmark output labels this
shape as 1,026 nodes; the authored column plus its children has 1,027 nodes.

| Service workload, 100 updates | Before | Binding patches |
| --- | --- | --- |
| Update total | 6,874.552–6,962.127 ms | 619.242–662.531 ms |
| Per update | 68.746–69.621 ms | 6.192–6.625 ms |
| Full-template control total | 6,977.020–7,093.618 ms | 6,950.632–7,099.270 ms |

The within-executable full-template/patch ratio is 10.549–11.299x. CI gate
`affected_template_eval_speedup` now has baseline 6.0 and tolerance 25%, requiring
at least 4.5x. All three final samples pass. The runner also checks patch counts,
absence of narrow rebuilds, pixel equality, structural fallback, and atomic
failure/recovery. An exploratory run of the unchanged executable failed its old
1% assertion: full 7.008681 s, selective 6.963247 s, ratio 1.006525x; it was not
silently counted as a passing baseline gate.

**Navigation limitation.** Same machine/profile, final alternating samples of
`navigation_frame_cost_profile`: 1920-wide shipped bar, 108 nodes, 60 events per
loop, compositor-region backdrop policy. Its catalog still lacks a `mesh.wm`
provider. These are per-event values, including events that do not paint.

| Navigation loop | Before | Binding expansion |
| --- | --- | --- |
| Audio poll (read) | 2.503–2.801 ms | 3.037–3.227 ms |
| Media poll (unread) | 0.012–0.015 ms | 0.013–0.016 ms |
| Pointer move | 0.813–0.976 ms | 0.908–0.967 ms |
| Paint only | 0.510–0.711 ms | 0.536–0.843 ms |
| Render hooks alone | 0.884–1.068 ms | 1.011–1.219 ms |

The navigation audio path regresses; the synthetic direct-service improvement
is not a claim of an overall shell improvement. Tracking overhead in the
existing render-hook workload remains open under D1 in the backlog. Removing
redundant dependency queries and avoiding unchanged index reconstruction did not
eliminate that regression. Other loop ranges overlap.

**Validated.** Final serial release shell: 851 passed, 29 failed, 132 ignored;
failure names exactly match the saved pre-session executable (847 passed,
29 failed, 132 ignored). Final focused debug invalidation group: 64 passed,
2 failures reproduced by the saved executable, 14 ignored. Scripting: 298 passed,
0 failed, 26 ignored; expressions: 6 passed. Frontend: 84 passed, 2 failed,
21 ignored; both failures reproduce in a clean HEAD worktree, which was removed.
The earlier complete debug shell run had 852 passes and 27 baseline failures,
before the added rollback/recovery regression. Workspace formatting, shell syntax
for the CI runner, and `git diff --check` pass. All pending notes retain backlog
links. Existing settings changes are preserved.

## 2026-10-13 — D1 derived expressions and tracked effects replace frontend render hooks

Area: frontend scripting and binding updates · uncommitted workspace.

Automatic frontend `render()` scheduling is retired with a compiled-component
migration diagnostic. Shipped frontend hooks now use lexical template helpers
or `effect(fn)`. The clock writes public time at minute boundaries through its
owned task instead of formatting on every frame. Effects track public scalar
and service-field reads, conservatively observe compound public inputs, settle
in registration order under callback budgets, and run cleanup before replacement
and on cancellation, reload, or unmount. Independent failures remain local.
Identical live child bindings are reused. Effects waiting on bindings settle
before handlers so optimistic wheel/touchpad changes are not overwritten.
Input equality accounts for host integers round-tripping as Luau floats inside
props. Dependency selection uses the Rust read cache instead of Lua table probes.

**Measured navigation.** Release, 1920-wide shipped navigation bar, 108 nodes,
60 events per loop, compositor-region backdrop policy, three alternating paired
samples on the same machine. Saved executables read module files at their baked
workspace path: each baseline ran in a private bubblewrap mount with matching
HEAD frontend sources; current sources were snapshotted for the final paired
comparison. Workspace module files were never swapped. The fixture still has
no `mesh.wm` provider. These figures divide by all events, including no-paint events.

| Loop, ms/event | Before D1 | Current derived/effect implementation |
| --- | --- | --- |
| Audio update | 3.469–3.726 | 3.280–3.328 |
| Unread media update | 0.014–0.014 | 0.016–0.017 |
| Pointer move | 1.047–1.160 | 1.036–1.090 |
| Paint only | 0.588–0.766 | 0.488–0.724 |
| Hooks / unchanged effects | 0.789–1.081 | 0.015–0.025 |

An additional three paired samples against the binding-expansion executable
from the start of this session measured audio 3.943–4.042 ms before versus
3.304–3.445 ms after; hooks 1.196–1.213 ms versus effects 0.015–0.028 ms.
Earlier historical ranges were taken under different machine conditions and
are retained above in their original entry; they are not an interleaved
comparison against this migration. Unpaired exploratory current runs measured
audio 3.348–3.428 ms and effects 0.025–0.028 ms. Pointer and paint ranges overlap;
this entry does not claim a general rendering speedup or an idle-wakeup result.
A 1,200-event audio-only perf sample attributed changed-frame work largely to
style resolution and retained layout snapshots; it is diagnostic evidence,
not a before/after benchmark or a reason to fold D7 into this change.

**Binding workload.** Release, column plus 1,024 static texts, one service text,
and one inert label: 1,027 authored nodes, 100 alternating one-field updates.
Three current samples measured full-template control 6,971.667–7,027.274 ms and
binding updates 610.418–635.192 ms (6.104–6.352 ms/update), ratio
10.976–11.512x. Pixels match and exactly one node patches. Existing gate
`affected_template_eval_speedup` requires 4.5x and passes all samples.

**Effect gate.** Release, 32 service-reading label effects, 1,000 alternating
unchanged and forced flushes per sample. `unchanged_effect_inputs_speedup`
requires 2x. The performance runner also runs effect lifetime, failure, input
equality, and legacy-hook retirement correctness checks. Final repeated
measurements are recorded in the following entry if needed.

**Validated.** Serial release shell: 852 passed, 29 failed, 132 ignored, with
exactly the saved pre-migration failure names. Parallel release: 850 passed,
31 failures, 132 ignored; the three additional scheduler failures are the
known load-sensitive tests, while one baseline profiling failure passed.
Debug shell: 853 passed, 28 failed, 132 ignored; its differing debug-snapshot
failure passes alone. Release scripting: 306 passed, zero failed, 27 ignored.
Frontend: 85 passed, the same two independently reproduced baseline failures,
21 ignored. The lexical-helper test confirms private helpers are allowed in
expressions without becoming public component fields. Workspace formatting,
runner shell syntax, diff whitespace, and pending-note links pass. Existing
settings changes remain byte-for-byte preserved.

A standalone scripting release build initially found an old cached service
contract artifact missing `ContractStateField.default`. Cleaning only that
package's generated release artifacts and rebuilding resolved it; source
contracts were unchanged. D1 leaves the backlog; structural reconciliation,
compound dependency precision, backend async, and the other direction tracks
remain open targets.

### Final effect-gate measurements

Same release workload described above, three samples: unchanged flushes
4.779–7.755 ms total versus forced callbacks 245.114–354.096 ms total;
45.657–51.291x. Gate `unchanged_effect_inputs_speedup` requires 2x and all
samples pass. The full release scripting suite includes 306 passes, zero
failures, and 27 ignored benchmarks.

## 2026-10-13 — D5: core popover disclosure on `navigation_hover_profile`

Release, `navigation_hover_profile` (25 cycles × 4 triggers, 400 steps,
100 popover opens), five interleaved runs each, `f0ef694c` in a worktree
against the D5 tree. The profile now finds triggers by `aria-haspopup`
because they no longer carry `pointerenter` handlers; the input sequence is
unchanged.

| Metric | `f0ef694c` (script hover intent) | Core disclosure |
| --- | --- | --- |
| Step p50 | 2.131–2.283 ms | 1.855–1.889 ms |
| Step p90 | 4.341–4.620 ms | 2.803–2.936 ms |
| Dispatch p50 | 0.238–0.248 ms | 0.038–0.039 ms |
| Popovers open at the end | 0 | 0 |

Trigger and popup enter/leave no longer run Luau handlers; the controller
updates a deadline in Rust and calls into script only to open or close.

`navigation_frame_cost_profile`, same five interleaved runs, pointer move:
1.405–1.727 ms per frame before, 1.320–1.706 ms after. The machine slowed
partway through (paint only rose from about 0.27 to 0.6 ms in both trees), so
this only rules out a large regression.


### 2026-10-13 — D7 shared theme aliases and typed scalar projections

Reviewed the rejected full-restyle `StyleShareCache` experiment before changing
resolution. This change retains token values rather than computed node styles.
Theme snapshots lazily share reference-bearing token resolutions across clones;
mutable accessors detach the cache. Missing names do not enter that cache.
Style resolvers share typed color/number projections across frames in thread-local
LRUs bounded to 16 revisions and 512 values per revision. Per-node custom values
and component props retain precedence. Other property lowering remains open.

Release profile, three repeated paired microbenchmark runs:

| Workload | Control | Cached/typed | Ratio | Gate |
| --- | --- | --- | --- | --- |
| 32-token scalar alias chain, 20,000 reads | 120.271–126.262 ms recursive graph resolution | 1.057–1.095 ms snapshot reuse | 113.817–116.862x | `shared_theme_alias_resolution_speedup` >= 2.0 |
| One rgba color and one px number, 200,000 pairs, warmed token lookup in both paths | 38.043–77.055 ms repeated parsing | 13.658–30.539 ms typed reads | 2.523–3.048x | `typed_theme_scalar_reads_speedup` >= 1.2 |

These are token-resolution/parsing measurements, not end-to-end theme-switch
speedups. Validation: theme debug and release suites 33 passed / 1 ignored;
style resolver debug and release suites 50 passed / 38 ignored. Tests cover
snapshot sharing, clone detachment, serialization, module/set/remove invalidation,
root-specific cycle/missing/malformed diagnostics, fallback behavior, override
precedence, and cache bounds. Both gates are wired into `tools/check-performance`.

### 2026-10-13 — D7 indexed literal operations

Indexed literals now carry property-specific typed operations, so applying them
switches on the operation rather than matching a property name against a generic
value kind. Dynamic declarations keep their validated resolver path. This also
fixes numeric inherited text literals bypassing the `inherit` guard and marking
font-size/weight/line-height explicit.

Release profile, 8 numeric declarations x 200,000 applications; three paired
runs compare an eight-property string dispatch with pre-indexed operations:
3.372–4.841 ms control versus 2.221–2.492 ms operations, 1.518–1.942x.
Gate: `typed_literal_operation_dispatch_speedup` >= 1.05, wired into
`tools/check-performance`. This measures dispatch only, not whole restyles.
Style resolver debug/release suites: 52 passed / 39 ignored. A parity test
compares supported indexed operations with string resolution across zero,
numeric, edge, percent, size-keyword and color values; an inheritance regression
test checks explicit masks. The preceding full serial elements run had
276 passed / the same 10 known fixture failures / 59 ignored.

### 2026-10-13 — D7 separate selector dependencies from candidates

Compound selectors now register state dependencies separately from their forward
candidate bucket. A class/id/tag compound no longer enters the global state
bucket merely because it depends on hover/focus. Reverse dependencies are
collected recursively and deduplicated per rule, preserving invalidation for
multi-state and nested selectors.

Release profile, 1,000 distinct `.row-N:hover` rules, one matching hovered row,
10,000 indexed candidate/match passes, three paired runs: 78.860–80.115 ms with
the former global state spill versus 0.287–0.297 ms with structural buckets;
265.676–278.827x. Gate `structural_selector_bucket_speedup` >= 4.0 is wired into
`tools/check-performance`. This is a selector candidate workload, not a complete
hover-frame speedup. Scoped debug tests: 53 passed / 40 ignored. Full serial
release elements: 279 passed / the same 10 known fixture failures / 61 ignored.
The regression test compares indexed matching with a full selector scan for
state/class changes and verifies deduplicated reverse dependencies.

### 2026-10-13 — D7 expanded literal dispatch regression (rejected ordinary inlining)

Expanding the typed literal operation table to keyword and layout longhands
preserved semantic parity but failed `typed_literal_operation_dispatch_speedup`.
Release profile, 8 numeric declarations x 200,000 applications: the first
unannotated run measured 3.656 ms string control versus 4.236 ms typed dispatch
(0.863x). Three runs with an ordinary `#[inline]` hint measured
2.764–3.397 ms control versus 4.584–5.237 ms dispatch (0.528–0.741x).
The release binary still emitted an out-of-line `apply_typed_literal` function.
The ordinary-hint version is rejected; forced inlining is being checked before
accepting or reverting the expansion. The existing 1.05x gate remains unchanged.

### 2026-10-13 — D7 longhand expansion reverted after forced-inline gate failure

Follow-up to the preceding expanded-dispatch experiment: forced inlining removed
the emitted assignment function, but the same release eight-operation workload
measured 3.200 ms control versus 3.119 ms typed dispatch (1.026x), below the
unchanged 1.05x gate. The keyword/layout-longhand expansion and inline annotations
were reverted. The smaller property-specific operation table remains, with
expanded parity inputs and separate ownership in `resolve/literal.rs`. Broader
lowering needs a representation that preserves scalar dispatch costs; do not
retry one larger flat operation enum without checking this measurement.

## 2026-10-17 — CMP-13 child-settings cache key experiment

Debug test profile, `CARGO_INCREMENTAL=0`, local x86_64 development host under
`nix develop`; `child_settings_resolution_workload`, four runs of 2,000 child
settings projections with 32 declared props and no stored overrides. Direct
resolution took 2.460–3.990 ms; the first cache, keyed by module plus deep prop
schema equality on every lookup, took 3.195–5.422 ms. This key design is rejected:
comparing the complete schema costs more than resolving an empty namespace.
The replacement uses the canonical source path within the immutable catalog /
settings snapshot, with cache invalidation on source, catalog or settings
replacement. Populated-namespace and replacement-key measurements follow after
validation. No performance gate is claimed for this experiment.


## 2026-10-18 — rejected glass-interior and separate state-hash experiments

Area: liquid-glass raster and backend state publication. AMD Ryzen 7 7840HS,
release (thin LTO, one codegen unit), CPU Skia raster for glass. Reviewed the
rejected-experiments table before starting.

A separate keyed `Value::hash` pass removed retained JSON cloning but added a
second content traversal after validation. On 128-row, 12,626-byte snapshots,
2,000 unchanged publications per sample, two attempted interleaved samples took
177.458–314.765 ms before versus 226.492–274.504 ms after. The second sample
failed `validated_state_publication_profile`'s 1.05x gate; no changed-state win
is claimed for this design. The replacement fuses the fingerprint into the
existing bounded serialization writer.

An SkSL early return when the signed distance was outside the refracting rim
preserved reference pixels but regressed rounded pills. Three interleaved,
warmed samples of ten 180×40 draws (radius 20, blur 5, depth 12, edge 11,
dispersion 1.5; cached 1920×1080 backdrop) took 9.269–9.338 ms before versus
10.524–10.660 ms after (0.87–0.89x). A single ten-frame 360×240 card probe
(radius 25, blur 6, depth 40, edge 30, dispersion 4) took 107.834 ms before
versus 100.134 ms after (1.08x), failing `glass_interior_speedup`'s 1.2x gate;
the run stopped there. Reverted this shortcut. The separate direct image-shader
path for zero-edge, zero-dispersion wallpaper passed its 1.2x gate and remains.


## 2026-10-18 — fused state hash rejected; fast keyed value hash passes

Follow-up to the preceding state-hash experiment. AMD Ryzen 7 7840HS,
release (thin LTO, one codegen unit), 128 nested device records / 12,626 encoded
bytes, 2,000 publications per sample.

Fusing FNV-1a into the bounded serialization writer still spent too much time
hashing bytes, including JSON punctuation. Three controlled first-sample
attempts took 178.085–191.996 ms baseline versus 202.623–204.492 ms candidate
(0.87–0.95x); each aborted at the 1.05x unchanged-state gate. Reverted the writer
and shared-runtime API changes completely.

An isolated hash-only probe on the same value, 10,000 hashes × three runs,
measured std `RandomState` at 179.511–180.178 ms versus `ahash::RandomState` at
90.767–93.048 ms. This supplied new evidence for revisiting the separate hash
pass with a different implementation. The final publication harness guards the
input at each legacy validation boundary with `black_box`; its common snapshot
clone, callback budget reservation, and payload drop remain in both paths.

With keyed `ahash`, three warmed, alternating-order samples passed
`validated_state_publication_profile`'s 1.05x gate in both workloads:

| Workload (2,000 publications) | Legacy validation + retained clone | Validated snapshot + fingerprint | Paired speedup |
| --- | --- | --- | --- |
| Unchanged | 176.038–178.055 ms | 143.109–146.284 ms | 1.22–1.23x |
| Alternating generation field | 301.504–308.900 ms | 143.448–146.937 ms | 2.05–2.13x |

These are Rust publication-boundary measurements, including synthetic snapshot
construction by cloning the common input. They exclude Lua conversion, channel
transport, shell contract validation, and rendering; no whole-frame speedup is
claimed. Final implementation/validation is recorded below when the batch lands.


## 2026-10-18 — coalesced reload maintenance and blocking file-watch control

Area: idle scheduling. AMD Ryzen 7 7840HS, workspace release profile (thin LTO,
one codegen unit). Removed the completed idle-wakeups item from the backlog.

Healthy-watcher theme, settings, frontend, and watch-set checks now share the
same two-second deadline, instead of completing and rearming independently.
The scheduler includes the watch-set deadline explicitly. An unavailable
watcher uses the existing shorter scan intervals; filesystem events force
immediate checks. A dedicated control eventfd wakes the watcher for replacement
and shutdown, allowing it to block on inotify/control readiness instead of
sleeping for 20 ms between command checks.

**Measured.** `coalesced_reload_wakeup_profile`, three deterministic completion-
phase variations across 60 maintenance passes / 120 modeled seconds, produced
180 independent reload deadlines versus 60 shared deadlines in every run.
This measures deadline coalescing, not observed whole-session shell wakeups.
`watcher_idle_wait_profile`, three paired 160 ms idle waits, measured 7 polling
wakeups versus 0 blocking-wait wakeups in every run, excluding shutdown. Both
structural count gates are included in `tools/check-performance`.

**Verified.** Release: four watch-set/worker tests, eight scheduler tests, three
watcher lifecycle tests, retired-generation rejection, and render-stall backoff
passed. Worker tests cover idle rebinding, no initially bound directories,
file-change delivery, and explicit shutdown wakeup. The architecture overview
records the maintenance and fallback contract. Full live-desktop CPU/fork-rate
measurement remains outside these isolated wait/deadline gates.


## 2026-10-18 — validated backend publication and measured glass wallpaper fast path

Area: backend state publication and software backdrop raster. AMD Ryzen 7
7840HS, workspace release profile (thin LTO, one codegen unit). Removed the
completed backend-emit and glass profiling/wallpaper items from the backlog.
The other 23 performance items remain open. Earlier rejected experiments above
are retained, including the reverted glass-interior shortcut.

**Backend implementation.** Backend callbacks return immutable `BackendState`
values. Their private constructor validates session and transport byte/depth
limits once, reserves callback output, and computes a keyed `ahash` fingerprint.
`emit`, `emit_json`, `emit_unavailable`, and exported global state all use that
constructor. Snapshot extraction moves the already validated value; publication
moves its JSON into the channel and retains only the fingerprint. The last
fingerprint advances after a successful send. No JSON encoding, exact-equality
clone, or second validation is retained in the orchestrator's publication path.
`ahash` was already in the dependency graph and is now a direct scripting
dependency.

**Final backend measurements.** `validated_state_publication_profile`, 128
nested device rows / 12,626 encoded bytes, 2,000 publications per sample, three
warmed alternating-order samples per workload immediately after the final build:

| Workload | Legacy validation + retained clone | Validated snapshot + fingerprint | Paired speedup |
| --- | --- | --- | --- |
| Unchanged | 179.684–337.302 ms | 146.020–194.202 ms | 1.09–1.74x |
| Alternating generation field | 308.638–316.087 ms | 147.779–149.549 ms | 2.07–2.12x |

All samples passed the 1.05x gate. The immediate post-build unchanged samples
have wider clock/load variance than the earlier controlled 1.22–1.23x result;
both ranges are recorded rather than dropping the outlier. These remain Rust
boundary microbenchmarks, not end-to-end script or frame timings. For
reproducibility, the exploratory hash-only probe in the preceding entry used
standalone `rustc -O -C lto=thin` with default codegen units; the publication
gates use the workspace release settings above.

**Glass implementation.** Zero-edge, zero-dispersion backdrop draws reuse the
prepared image shader directly, retaining source alpha, output-coordinate
mapping, blur preparation, and the same rounded-rect clip. Refraction and
highlighted rims use the original lens shader. `glass_raster_profile` retains
an independent original SkSL reference for the wallpaper A/B comparison.

**Final glass measurements.** Cached cover-fit source and precompiled shaders,
three alternating-order samples of ten CPU raster draws per case. Allocation,
image decode, Lua, display-list construction, SHM copy, and compositor time are
outside this draw-only benchmark:

| Unrefracted output | Original lens, ten draws | Direct image shader, ten draws | Paired speedup |
| --- | --- | --- | --- |
| 1920×1080 | 1,918.276–2,049.525 ms | 51.430–52.950 ms | 37.19–39.01x |
| 3840×2160 | 7,736.758–7,956.938 ms | 208.691–209.469 ms | 37.03–38.13x |

`glass_raster_profile` passes `unrefracted_wallpaper_speedup`'s 1.2x gate at
both sizes and is included in `tools/check-performance`. Regular lens costs
are measured, not optimized by this batch: three ten-draw samples each give
0.968–0.981 ms/draw for a 180×40 pill (radius 20, blur 5, depth 12, edge 11,
dispersion 1.5), 10.767–10.921 ms/draw for a 360×240 card (radius 25, blur 6,
depth 40, edge 30, dispersion 4), and 261.300–262.314 ms/draw for a 1920×1080
stress lens with the card's filter. All glass samples use a cached 1920×1080
backdrop. This does not claim that a retained idle wallpaper redraws every frame.

**Verified.** Final release tests: render 285 passed / 37 ignored; scripting
backend 127 passed / 1 ignored; backend orchestration 46 passed; the state and
glass performance gates passed. State regressions cover session/transport and
callback limits, nested changes, duplicate suppression, and failed delivery.
Glass refraction matches reference pixels exactly; unrefracted draws differ
by at most one 8-bit channel level for translucent fractional samples because
the direct image and runtime-effect raster paths round differently. Cases cover
blur, fractional origins, and asymmetric corners. Final `cargo check --tests -p
mesh-core-shell` and script syntax/changed-file whitespace checks pass.

The wider shell backend-lifecycle run has 37 passed / 5 failed. All five failing
names also fail in cached pre-change binary `mesh_core_shell-7a1a32dc7d159cd0`
(built 2026-10-17; 36 passed / 5 failed):
`backend_lifecycle_uses_explicit_active_provider_from_package_graph`,
`changing_ui_font_repaints_the_mounted_settings_surface`,
`committed_activation_replaces_the_previous_capability_grants`,
`frontend_module_activation_mounts_shipped_surface_live`, and
`legacy_graph_delta_uses_the_activation_coordinator_commit_boundary`. These
fixture/configuration failures are not claimed fixed by this performance batch.

**Backdrop dimensions clarification.** The cached 1920×1080 source above
refers to the regular-lens probes. Each wallpaper probe uses a prepared image
matching its own output dimensions (1920×1080 or 3840×2160).


## 2026-10-18 — RND-03 / RND-04: frame-plan derivations and visual damage on demand

Area: retained display list and shell damage. AMD Ryzen 7 7840HS, workspace
release profile (thin LTO, one codegen unit). Removed the RND-03 / RND-04
backlog item.

**RND-03.** `refresh_frame_plan` built per-node payload, transform, and
scroll-scope arrays on every update; nothing on the paint, presentation, or
scene-thread paths read them. `FramePaintPlan::nodes()`, `transforms()`, and
`scroll_scopes()` now derive them from the plan's immutable command topology
when asked. The plan keeps topology, effects, replay spans, and damage.

**RND-04.** The shell built a whole-tree `NodeId -> DamageRect` map every
painted frame and kept it for the next frame, though it only looked up dirty
nodes, and only on frames with reorder/transform/opacity/material bits. It
now keeps the previous immutable command snapshot plus its content clip. On
those frames it scans the previous and current snapshots for the dirty ids;
other frames do no visual-damage work.

**Measured.** `frame_plan_derivation_and_visual_damage_profile`, a 1,261-node
display list (60 rows × 20 text cells), a one-node text change per frame,
2,000 iterations, three runs:

| Workload | Before | After | Speedup |
| --- | --- | --- | --- |
| Sparse text update (eager plan + whole-tree map vs update only) | 794.4–809.2 ms | 177.9–181.9 ms | 4.45–4.52x |
| Visual-dirty frame lookup (whole-tree map vs two filtered scans) | 269.1–270.4 ms | 130.1–134.0 ms | 2.02–2.07x |

The first row is the display-list update path alone, not a whole frame. On the
1920-wide navigation bar `retained_display_list_update` was 0.101 ms/frame
before this change (`navigation_frame_cost_profile`, paint-only loop), so the
bar-level win is a fraction of that. Gates `lazy_frame_plan_speedup` (2.0x)
and `filtered_visual_damage_speedup` (1.5x) are in `tools/check-performance`.

**Verified.** Release: render 285 passed / 38 ignored. Shell lib: same failure
set (50) before and after, diffed by name against a stashed baseline.


## 2026-10-18 — RND-02: layout changes damage only rebuilt scroll viewports

Area: retained display-list damage. AMD Ryzen 7 7840HS, workspace release
profile. Removed the RND-02 backlog item.

Content inside a retained scroll scope has no offsets in its signatures, so
any layout-class dirty bit used to damage **every** anchored viewport on the
surface. A viewport is now damaged only if its owner's retained subtree was
rebuilt (owner or a descendant dirty, an ancestor forcing a rebuild), appeared,
or disappeared. Reused owners replay their content unchanged at the same anchor.
A first version compared only the owner's scope geometry; it missed a nested
scroll inside retained content (`nested_scroll_inside_retained_content_matches_fresh_paint`
caught it) and was replaced by the rebuilt-subtree rule.

**Measured.** `label_resize_scroll_viewport_damage_profile`: 960×480 surface
with three 80-row scroll areas (240/480/240 wide) and a status label outside
them whose width changes every frame, 200 frames, three runs each. Damage is
deterministic:

| | Damaged px/frame | Share of surface | Update time, 200 frames |
| --- | --- | --- | --- |
| Before | 425,791 | 92.4% | 68.6–99.0 ms |
| After | 3,391 | 0.7% | 65.6–68.1 ms |

The win is in repainted pixels downstream of the display list, which this
profile does not time; update cost is unchanged. Gate
`label_resize_viewport_damage_percent` (upper 1.0%) is in
`tools/check-performance`. `settings_scroll_frame_gate` still passes (p50
5.647 ms, p90 6.669 ms, 90 frames).

**Verified.** Release render 286 passed / 38 ignored, including the new pixel
regression `layout_change_damages_only_scroll_viewports_whose_scope_moved`
(label resize damages neither viewport; moving one damages only it; partial
repaint equals fresh paint). Shell lib failure set unchanged apart from the
five theme tests fixed earlier today.


## 2026-10-18 — SH-05 / SH-06 fixed; SH-13 measured and left alone

AMD Ryzen 7 7840HS, workspace release profile. Removed the SH-05 / SH-06 /
SH-13 backlog item.

**SH-05 — font-alias cache thrash.** The shell sets each module's font aliases
before painting its surface. Any change cleared the text layout cache, glyph
atlas, and named-family availability cache, and bumped the measurer revision
(which also makes retained layout remeasure every text node). Two surfaces
with different alias maps did that on every switch. Alias maps are now
interned per font-system generation, and the measurer revision is
`base × 64 + alias-set id`. A surface switching back gets its old revision
and its cached layouts. The glyph atlas (keyed by resolved face) and
availability cache (raw family name) no longer clear on alias changes;
font-database and resource-revision changes still clear everything.

`alternating_font_alias_surfaces_profile`: two alias sets (none / `Inter` →
`DejaVu Sans`) alternating for 200 frames, 40 labels each, three runs:

| | Time | Layout hits / misses | Distinct measurer revisions |
| --- | --- | --- | --- |
| Before | 91.1–93.5 ms | 0 / 8,000 | 200 |
| After | 6.4–7.6 ms | 7,920 / 80 | 2 |

Gate `alias_alternation_layout_hit_ratio` (≥ 0.95). The retained-layout
remeasure this also avoids is not timed here.
`interned_alias_sets_never_share_layouts` checks that measurements under each
alias set equal a fresh renderer's.

**SH-06 — double `Debug` formatting per effect.** `effect_fingerprint` and
`effect_weight` each built `format!("{request:?}")`, at enqueue and again at
dispatch. One streaming pass into a hashing/counting `fmt::Write` now runs at
enqueue; the weight is stored on the effect. `effect_identity_single_pass_profile`,
1,000 `ServiceCall` slider commands × 3 rounds, three runs:

| Payload | Two `Debug` strings | One streaming pass | Speedup |
| --- | --- | --- | --- |
| 2 KB | 11.7–14.7 ms | 5.8–8.0 ms | 1.84–2.19x |
| 50 KB | 203.4–204.7 ms | 111.8–115.2 ms | 1.76–1.83x |

Gate `effect_identity_single_pass_speedup` (≥ 1.5x, 50 KB). The remaining
~37 µs per 50 KB effect is the `Debug` walk of the JSON payload itself.

**SH-13 — idle watch-set rebuild: measured, not changed.** With a healthy
watcher, `reconcile_file_watcher` rebuilds, sorts, and compares the watch-path
vector every two seconds. `idle_watch_set_reconcile_profile` on the repository
graph (52 modules, 121 paths, no mounted components), 2,000 passes: 223.4 ms,
**112 µs per pass**, about 0.006% of one core at the 2 s cadence. An input
fingerprint cache would add invalidation risk for no measurable win. The
periodic metadata stat of component sources is the deliberate lost-event
safety net from the reload-maintenance entry above.

**Verified.** Release render 287 passed / 40 ignored; shell lib failure set
unchanged (45, diffed by name).


## 2026-10-18 — UI-11: keyframe rules compile once per instance

Area: shell keyframe animation. AMD Ryzen 7 7840HS, workspace release profile.
Removed the UI-11 backlog item; this is also evidence for S09-PERF-002.

Every animation frame, for every animated node, the shell cloned (or, for
theme keyframes, re-resolved) the stops, hashed every declaration for the
instance fingerprint, cloned the full `ComputedStyle` per stop to re-apply
string declarations through the resolver, built a `KeyframeRegistry`, and
cloned the rule and the active timeline back into their maps. Now:

- `KeyframeSource` caches each animation name's stops (`Arc`), their
  fingerprint, and declared properties per theme revision; the cache clears on
  theme change and component recompile.
- `CompiledKeyframeRule` keeps the resolved rule with its inputs (theme
  revision, props fingerprint, tag, exact `ComputedStyle`) and is rebuilt only
  when one differs. The keyframe base is restored to authored values before
  sampling, so the input style is stable while an animation runs.
- `ActiveKeyframeAnimation::current_with_rule` samples without a registry;
  timelines update in place.

**Measured.** `keyframe_animation_frame_profile`: N `<box>` nodes running a
three-stop opacity + `translateX` keyframe animation, 512×8 surface, 300 frames
after 4 warm-up frames, whole `paint()` per frame, three runs each:

| Animated nodes | Before (µs/frame) | After (µs/frame) | Speedup |
| --- | --- | --- | --- |
| 1 | 46.4–53.2 | 43.4–52.6 | ~1.0x |
| 10 | 153.7–179.0 | 116.5–148.5 | 1.2–1.3x |
| 100 | 1,322.5–1,345.4 | 987.7–1,053.4 | 1.27–1.34x |

With temporary probes around the keyframe apply step only (100 nodes, 300
frames): 170.5–174.7 ms before vs 75.0–84.8 ms after. Each probe pair costs
about 1.7 µs (see the clock note below), so net of probe overhead the apply
step is ~2.5–2.9x faster. The rest of the frame is restyle, layout, and paint.
Gate `keyframe_compilations_per_instance` (upper 1.0): 100 compilations over
300 frames for 100 instances.

**Clock note for this workstation.** The kernel clock source is `hpet`
(`acpi_pm` the only alternative; no TSC), so `Instant::now()` costs about
0.85 µs here. Per-node timing probes therefore inflate results heavily, and
hot paths that read the clock per node or per text layout miss cost more on
this machine than on a TSC system.

**Verified.** Release: animation crate 44 passed; shell lib failure set
unchanged (45, diffed by name), including the keyframe easing/lowering tests.


## 2026-10-18 — CMP-04 / CMP-09 / CMP-10 / RES-15, and a coarse frame-budget clock

AMD Ryzen 7 7840HS (`hpet` clock source, `CONFIG_HZ=1000`), workspace release
profile. Removed the CMP-04 / CMP-09 / CMP-10 / RES-15 backlog item.

**CMP-04 / CMP-10 — expression cache and parser threads.**
`compile_expression` held the global cache lock while spawning and joining a
fresh 16 MB-stack thread for every new expression, and the cache never
evicted. Parsing now runs on one long-lived `mesh-expression-parser` thread
(same stack size; `catch_unwind` keeps the non-ASCII panic diagnostics), with
the lock released while parsing. The cache has two generations: hits in the
old generation are promoted, and the total is capped at 4,096 expressions.
`cold_expression_compile_profile`, 2,000 distinct expressions, three runs:
thread per parse 266.5–285.5 ms vs parser worker 72.1–74.7 ms (3.70–3.82x).
Gate `expression_parser_worker_speedup` (≥ 1.2x).
`cache_stays_bounded_and_keeps_recent_expressions` covers the bound.

**Frame-budget clock (found while measuring CMP-09).** The Luau interrupt
fires at every call/return boundary and loop back-edge. Each firing took a
mutex and read `Instant::now()` to enforce the 50 ms `frame_budget_us`. On
this HPET machine that read is ~0.85 µs, and one template expression with
`__index` metamethod lookups hits many checkpoints. The window start is now an
`AtomicU64` from `CLOCK_MONOTONIC_COARSE` (vDSO read of the cached tick, 1 ms
resolution here), which is ample for a 50 ms bound.
`frame_budget_aborts_a_long_running_callback_before_the_instruction_budget`
still passes. This applies to every Luau callback in the realm, not only
templates.

**CMP-09 — per-call template-expression work.** Each call created Lua strings
to look up the closure table and the full expression source, built a `locals`
table even when empty, walked the expression's member-read table, and
allocated several `String` cache keys. Bound closures and member-read tables
are now cached by source in Rust (cleared on reinstall and script reload);
empty locals pass `nil`; the Lua side bumps `member_reads[0]` when it records
a new name, so the host re-reads that table only when its version changes.

`template_expression_call_profile`: one row expression with `{item, index}`
locals × 200 rows, and 20 empty-locals member expressions, 10,000 calls each,
three runs:

| Step | Row call with locals | Empty-locals call |
| --- | --- | --- |
| Before | 21.94–31.93 µs | 11.68–14.08 µs |
| Coarse frame clock | 7.04–7.18 µs | 3.35–3.39 µs |
| + cached handles / `nil` locals | 4.68–4.88 µs | 1.15–1.29 µs |

A 200-row `{#for}` that evaluated one row expression in 4.4–6.4 ms per frame
now does so in about 0.95 ms on this machine. No relative gate: both arms
would need the old runtime in the same binary. The profile is kept for
re-measurement. TSC-clocked machines will see a smaller clock win.

**RES-15 — ICU formatters.** `plural_category` and `format_number_value`
parsed the locale and constructed `PluralRules` / `DecimalFormatter` per call.
Both are now cached per thread by locale string (8 locales, oldest evicted;
build errors are cached too). `cached_icu_formatter_profile`, 200 plural +
200 number calls × 50 frames, three runs: 3.97–4.80 ms per-call construction
vs 0.81–1.28 ms cached (3.11–5.32x). Gate `cached_icu_formatter_speedup`
(≥ 2x).

**Verified.** Release: expression 7 passed; scripting 339 passed / 29 ignored;
locale 28 passed; frontend the two known failures; shell lib failure set
unchanged (45). `mesh-tools-lsp` `shipped_manifests_validate_cleanly` fails on
an unrelated manifest-schema drift (`permissions`), now a backlog item.


## 2026-10-18 — in-surface blur engine phases 0–2: correctness, contract, routing

AMD Ryzen 7 7840HS, workspace release profile. Phases 3–5 (caches) remain in
the backlog, gated on the D6 renderer prototype.

**Phase 0 — the suspected defect was real.**
`hover_inside_in_surface_frosted_panel_matches_full_repaint`: a chip inside a
blur(4) frosted panel over red/blue content, under `InSurfaceFilter`. The
partial repaint differed from a full repaint in **58 pixels** on the first
hover. `expand_damage_for_blur_regions` grew damage by one kernel reach,
clipped to the read region. That kept the backdrop *source* fresh, but the
painter re-blurred the whole expanded rect, and inside the panel the buffer
holds last frame's blurred output rather than the raw backdrop. Damage
touching a read region now unions the whole region. The existing
`sparse_repaint_with_backdrop_damage_expansion_matches_full_repaint` had run
under the compositor policy, where nothing is blurred in-surface; it now runs
in-surface. `BackdropRegion::reach` and `backdrop_kernel_reach` were removed.

**Phase 2 — per-element routing.** Under `CompositorRegion`, an element with
in-surface content beneath it (it has a read region) now also blurs that
content in the surface; one with nothing beneath (the navigation bar root)
still does no pixel work. Damage expansion follows: every policy but
`Rejected`. `compositor_policy_blurs_only_in_surface_content` checks both
cases (a frosted root's pixels equal the `Rejected` reference exactly).

**Phase 1 — contract.** 04 §10 states per-element routing and whole-region
partial repaint as shipped; backdrop root, clamped edges, and the cache as
targets.

**Cost.** `in_surface_backdrop_workload_profile`, 480×320 surface with real
text, blur(8), `InSurfaceFilter`, 200 frames, three runs each (the "before"
column is the old bounded expansion restored temporarily):

| Workload | Before | After |
| --- | --- | --- |
| (a) chip inside a 300×200 frosted panel toggling | 117.5–133.9 µs/frame, 4,032 px/frame (wrong pixels) | 926.8–952.8 µs/frame, 104,016 px/frame |
| (b) text list scrolling beneath a 480×48 frosted header | 841.2–877.7 µs/frame, ~108.7k px/frame | 882.7–969.2 µs/frame, ~157–165k px/frame |

(a) is the case the phase-3 blurred-backdrop cache turns into a blit; (b)
misses any cache by nature, as the plan says. The navigation bar is unchanged
under both policies: `navigation_frame_cost_profile` damage per volume change
stays 1.7% of the surface (default and `MESH_BENCH_BACKDROP=in-surface`).

**Verified.** Release render 288 passed / 41 ignored. In one of three full
runs `scene_thread::tests::discarded_output_leases_retire_outside_the_queue_lock`
failed under load; it passed in six isolated runs and is unrelated (backlog).
Shell lib failure set unchanged (45).


## 2026-10-18 — scroll frames keep retained pixels; whole-pixel scrolls shift in place

AMD Ryzen 7 7840HS, workspace release profile. Narrowed the scroll-raster
backlog item to the remaining cases.

**Finding: every scroll frame repainted the whole surface.** Two-finger input
and momentum ticks invalidated `PAINT` through `invalidate`/
`invalidate_style_path`, and `PAINT` sets `surface_pixels_invalid`. Each scroll
frame therefore cleared and replayed all 920×900 pixels, although the retained
display list already damaged only the scrolled viewport.
`invalidate_scroll`/`invalidate_scroll_tick` now mark the frame dirty without
invalidating pixels. Damage comes from the display list: retained viewports,
moved entries for non-retained scrollers, and scrollbars.

**In-place shift.** A frame that is scroll-only for retained scopes, whose
previous state the shell painted (`RetainedDisplayList::mark_painted`), plans a
`ScrollShift` per scope when everything painted beneath the viewport is a
full-cover solid fill. The composed viewport pixels are then content over a
constant colour, and an integral device-pixel move is exact. The shell moves the
retained buffer pixels (`PixelBuffer::shift_region_pixels`) and replays only:

- exposed strips;
- owner edge bands across the direction of motion (vertical scrolls keep side
  borders and side edges, which are constant down a column);
- beneath nodes' border bands and corner squares;
- scrollbar strips;
- overlays painted above the scope.

Presentation damage stays the whole viewport. Shifts are skipped for
fractional displacements, layers or backdrops inside or above the scope, a
visible tooltip, shell debug overlays in the buffer (new
`ShellComponent::buffer_overlaid`), and full-surface frames.

This deviates from the design note's separate transparent raster. Shifting
composed pixels needs no second buffer and no compositing, but only applies
over a uniform backdrop. The note now tracks the remaining cases.

**Measured.** `settings_scroll_frame_gate`, 920×900 Settings Appearance, 60
two-finger 4px frames + 30 momentum frames, three runs per step:

| Step | Frame p50 | Frame p90 |
| --- | --- | --- |
| Before | 5.580–5.691 ms | 6.512–6.643 ms |
| Scroll keeps retained pixels | 3.938–3.998 ms | 4.736–5.019 ms |
| + in-place shift | 2.720–2.785 ms | 4.097–4.836 ms |

Stage attribution (`MESH_SCROLL_STAGES=1`, which perturbs timing) for paint
traversal per frame: 4.631 ms before, 3.021 ms partial, 3.476 ms with the
shift under profiling. Text draws went 2.901 → 1.650 → 0.983 ms/frame. With
the shift, 59/60 finger frames move; fractional momentum frames replay, so p90
moves less. Gate `settings_scroll_shifted_fraction` (≥ 0.9) is in
`tools/check-performance`. A first version that replayed both side bands and
the scrollbar command's whole box was slower than plain partial repaint
(p50 4.607–4.777 ms): every content row intersected those full-height rects.

**Correctness and a limit found.** `settings_scroll_shift_matches_full_paint`
compares the retained buffer with a fresh full paint after every frame. Exact
equality is impossible for any partial repaint whose clip crosses a rounded
arc: Skia's anti-aliasing of a rounded rect (fill or border) depends on
whether the clip cuts it. A minimal 920×700 rounded window repainted under the
viewport clip differs from a full paint at its corner (worst alpha 57 vs 42).
A clip holding the whole corner still differs by ±1. Hover repaints already
have this. Shifting would carry such pixels inward from the exposed strip, so
replayed strips and bands grow until their inner edges miss content arc rows
(`ScrollShift::arc_rows`/`arc_columns`). The test allows ≤ 96 differing pixels
with channel delta ≤ 64 (measured worst: 71 pixels, delta 55, at the window
corner and a scrollbar end). A misplaced shift fails it by thousands of
pixels. The clip-dependent anti-aliasing is a backlog item.

**Verified.** Release render 290 passed / 41 ignored (new: planner
uniform/gradient cases, region shift). Shell lib failure set unchanged (45);
the parity test passes with 3+ shifted frames.


## 2026-10-18 — D7: keyword and layout properties lower to typed operations

AMD Ryzen 7 7840HS, workspace release profile.

**Measured first.** Counting declarations by path over an Appearance service
update (tree rebuild) gave about 3,150 applied per frame: 71% typed, 29% on the
string path. The string path was dominated by `flex-shrink`, `align-items`,
`justify-content`, `text-align`, `border-color`, `padding-inline`,
`flex-grow`, `padding-block`, `flex-direction`, `overflow*`, `display`,
`align-self`, and `flex-wrap`.

**Change.** Those properties are now `TypedLiteralOperation`s. The lowering
macro takes a per-entry setter, so two-field properties (`padding-inline`,
`padding-block`, the `overflow` shorthand) fit, and keyword parsing reuses the
string path's exact matches. `indexed_literal_operations_preserve_string_resolution_semantics`
covers every new property against an extended value matrix, including
`inherit` and unknown keywords. The unread `CachedLiteral::Static` variant was
removed, which also clears the long-standing `mesh-core-elements` dead-code
warning.

**Result.** After the change, 97.5% of declarations apply typed (string path
5,582 vs 63,107 over 70 frames). Remaining: `font-family`, `color` and
`background` with fallbacks, `transition`, and `exclusive-zone`.
`typed_keyword_declaration_profile`, 1.1M keyword declarations, three runs:
string path 128.5–136.8 ms vs typed 9.29–9.33 ms (13.8–14.7x). Gate
`typed_keyword_declaration_speedup` (≥ 5x).

The frame-level effect is small. `appearance_frame_cost_profile` style_restyle,
three runs each: 2.743–2.766 ms before vs 2.672–2.705 ms after (~1.02–1.03x),
because keyword matching on the string path was already cheap (~119 ns per
declaration). A `perf` profile of the same workload puts the remaining
restyle cost in node resolution, `ComputedStyle` clone/drop/eq (2.6/1.7/1.6%
of samples), and the per-frame style-animation pass (3.2%). The frame itself
(8.4–8.6 ms) is mostly the full tree rebuild an unrelated service update
triggers (tree_build 5.8–6.0 ms), the existing memo-restyle backlog item.

**Verified.** Release elements 277 passed / 10 failed: the same 10 names as the
baseline, diffed.


## 2026-10-18 — finalized component memo entries and D7 incremental matching

Base tree `beccc092` · area: component memo, style matching and accessibility.
AMD Ryzen 7 7840HS, workspace release profile (thin LTO, one codegen unit).
Reviewed the rejected-experiments table before implementation.

Component memo entries retain pre-animation computed styles, semantic metadata
and child text. Only projections are copied back: authored attributes, runtime
identity and loop placement stay independent, so input overrides, promotion,
lifecycle classes and keyed reorders do not become authored memo inputs.
Annotation validates reusable subtrees bottom-up. Style reuse checks the theme,
unique rule-index revision, props, container dimensions and inherited values;
semantic reuse also checks inherited eligibility and changed child text.
Sampled animation styles cannot masquerade as authored styles in a selective
rebuild. Complete identity validation remains mandatory.

D7 now indexes every class atom and pseudo-state dependency separately from
forward candidate buckets, including nested compounds and active theme rules.
Targeted updates check selector entry and exit before reapplying declarations;
unchanged matches keep their computed style and input snapshot. Inheritance
still propagates. Retained frames do not repeat rebuild-only memo validation.
The remaining string declarations stay in the backlog.

Shell builds defer the compiler's preliminary layout and preserve finalized
memo semantics until host finalization. Overflow clamping follows the final
layout; previews retain their complete compiler layout path. This is necessary
for finalized memo styles: a preliminary layout against them can reintroduce
expensive intrinsic text measurement before the final cascade.

**Measured.** Three interleaved before/after samples, both binaries pinned to
CPU 4 with `taskset -c 4`, with compilation finished before measurement:

| Workload | Before | After |
| --- | --- | --- |
| `appearance_frame_cost_profile`: 550 nodes, 920×900, 60 unrelated audio updates per sample | 10.832–10.869 ms/frame | 5.621–5.777 ms/frame |
| Same workload, profiled `style_restyle` (rule attribution enabled) | 3.030–3.089 ms/frame | 0.669–0.680 ms/frame |
| `navigation_frame_cost_profile`: 112 nodes, settled 1920×40, 60 audio updates | 1.648–1.688 ms/frame | 1.646–1.649 ms/frame |
| Same navigation tree, 5,000 audio-only updates (`MESH_BENCH_FRAMES=5000 MESH_BENCH_ONLY=audio`) | 1.572–1.637 ms/frame | 1.553–1.592 ms/frame |

Appearance improves about 1.9×. Navigation ranges overlap; do not claim a clear
full-poll speedup from the smaller style and normalization changes. Exploratory
unpinned short navigation runs varied substantially (updated binary
2.241–2.943 ms/frame); the new animation counter reported zero active-animation
frames, rejecting startup motion as the explanation. Pinning both versions to
one core removed that apparent regression. Use the affinity-controlled ranges
above rather than comparing uncontrolled short samples.

**Structural gates.** `finalized_memo_and_selector_dependency_profile`, three
release runs pinned to CPU 4:

- 513-node tree, 256 class/state rules, 200 clone/finalize cycles: forced full
  117.128–122.110 ms versus finalized memo 57.474–61.597 ms,
  1.915–2.125×. `finalized_memo_speedup` >= 1.5.
- 256 rules, 100,000 unmatched class changes: full selector scan
  386.543–388.317 ms versus reverse dependencies 6.240–6.438 ms,
  60.321–62.077×. `selector_dependency_update_speedup` >= 4.0.

Both gates are registered in `tools/check-performance` and
`config/performance-baseline.tsv`; these are structural workloads, not complete
surface rendering measurements.

**Rejected prototype.** Retaining finalized styles while keeping compiler
preliminary layout made the Appearance frame slower: three interleaved,
unpinned release samples of the same 550-node/60-update workload measured
10.665–11.395 ms/frame baseline versus 25.345–26.575 ms/frame prototype.
`perf` identified intrinsic shaping/font fallback in compiler layout. The final
implementation defers that duplicate pass. Sampling evidence is under ignored
`profiles/finalized-memo-2026-10-18/`.

**Verified.** Release shell: 864 passed / 45 failed / 138 ignored, with exactly
the baseline's 45 failure names. Elements: 284 passed / 10 failed / 64 ignored,
with exactly the baseline's 10 failure names. Frontend: 81 passed / the same two
known failures / 19 ignored. New regressions cover full-resolution parity,
selector removal, compound/theme dependencies, container/prop/index invalidation,
child names, inherited eligibility, authored input preservation, sampled styles,
hide/show template patches, and cached-versus-fresh pixels and semantics.
The existing scroll pixel parity test passes in the shell suite;
`settings_scroll_frame_gate` also passes: 90 frames, 90 paint passes, zero
restyles after the first and shifted finger-frame fraction 0.983333 (gate >= 0.9).
`cargo check -p mesh-core-shell --tests`, shell syntax and diff whitespace checks
pass. Scope ends with these three backlog items; later performance items remain
open. All nine pending design notes remain linked.


## 2026-10-18 — D8: native backend events and coroutine stream lifecycle

AMD Ryzen 7 7840HS, HPET clock source. Nix development shell, Rust 1.98.1,
workspace release profile (thin LTO, one codegen unit). Removed D8, the remaining
D2 stream/stop item, and the D-Bus subscription item from the backlog.

**Implementation.** Capability-gated D-Bus signal filters, PipeWire Node/Metadata
observation, route netlink groups and wlr foreign-toplevel events reuse the
inotify/socket stream ownership, bounded queue and lifecycle. Scripts receive
asynchronous readiness/failure and can cancel an individual generation-owned
handle. PipeWire owns its native objects on a blocking executor thread, woken
on cancellation; other subscriptions await Tokio readiness. PipeWire and Wayland
object counts and record sizes are bounded. Inotify overflow now fails explicitly.
No domain normalization or control policy moved into Rust.

Stream hooks run through D2 coroutines. The service loop removes only the next
callback's records and leaves later input budgeted until it settles, preserving
line/lifecycle order while commands continue. Suspended callbacks retain private
state publications and provider events; failure/cancellation releases them.
Suspended snapshots share the queued-output byte budget. Consecutive suspended
stream failures retain the three-failure terminal policy. Stop cancels earlier
tasks and runs as a coroutine with a two-second suspended-hook deadline. Zero
poll interval explicitly disables the poll branch.

NetworkManager and UPower prefer D-Bus; audio prefers native PipeWire. Missing
grants or asynchronous source failure retain monitor/poll fallbacks. NetworkManager
filters protocol properties against the state it actually exposes; UPower retains
its battery safety poll while reacting promptly to power-source/device changes.
The author contract is in `docs/modules/backend-events.md`. The Nix shell supplies
PipeWire headers, Clang/libclang and the isolated-test D-Bus daemon. D-Bus versions
are locked to releases compatible with the declared Rust 1.85 minimum; validation
here used 1.98.1, not an MSRV toolchain.

**Live provider measurement.** `live_provider_event_profile`, three repetitions,
UPower + NetworkManager + PipeWire providers in a live Wayland session. Each arm
runs five seconds: two seconds of startup settling, then three seconds counted.
The same binary forces native acquisition off for the monitor baseline and enables
native grants for the other arm. Only provider startup/state reads run, without
control commands. The harness services coroutine deadlines, stream batches and
poll-interval changes; its own two-millisecond sampling loop is instrumentation,
not the production scheduler.

| Metric across three runs | Monitor fallback | Native sources |
| --- | --- | --- |
| Monitor process starts for the three providers | 3–3 | 0–0 |
| State-read command invocations in the settled three-second window | 0–0 | 0–0 |
| Sampled peak D2 host-worker occupancy during the five-second arm | 4–4 | 4–4 |

This establishes removal of the three monitor subprocesses. It does not establish
a CPU/latency speedup or lower recurring fork rate: both arms issued zero state
queries in the short settled window, which does not include long safety polls.
The sampled host-worker occupancy is below the process-wide limit of 64; native
PipeWire's loop thread is separate from that pool.

**Rejected broad signal handling.** Before property filtering, three repetitions
of the same release workload produced four settled-window state queries in the
native arm versus zero in the monitor arm. Signal attribution showed Wi-Fi
Strength and Bitrate notifications. Filtering unexposed properties removed the
unnecessary bitrate refresh while preserving Strength and invalidated-property
updates; the final ranges above replace those exploratory results. The native
provider can still read state for meaningful changes that `nmcli monitor` omits.

**Structural gate.** `native_subscription_idle_profile`, three release runs,
one route subscription to link/IPv4/IPv6 address groups, 250 ms with an otherwise
idle network namespace. An idle `sleep` helper represents the subprocess resource
baseline: 1–1 child versus 0–0 native children. Native queue records during the
idle window: 0–0. Gates `native_subscription_helper_processes` and
`native_subscription_idle_events` (both upper 0) are registered in
`tools/check-performance` and `config/performance-baseline.tsv`. These count child
processes and emitted records, not whole-shell kernel wakeups.

**Verified.** Serial release: scripting 350 passed / 33 ignored; backend 48 passed;
capability 9 passed / 1 ignored. All 407 active tests pass. Regressions cover an
isolated real D-Bus daemon (filters, scalar/structured/empty bodies and invalidated
properties), grant/startup denial, netlink admission/cancellation, generation-safe
close, typed and legacy coroutine ordering, commands during suspension, delayed
failures, publication isolation, bounded pending snapshots, cancellation cleanup,
stop deadline, provider fallback and NetworkManager property relevance. The prior
async file-read test now waits for actual completion rather than assuming one
notification means completion.

Live PipeWire startup/teardown and supported wlr foreign-toplevel startup/teardown
pass in all three release samples. Shell and LSP test targets type-check. Changed
Rust files pass scoped rustfmt checks; shell syntax, manifest JSON, diff whitespace
and all nine pending-note backlog links pass. No whole-workspace suite was rerun;
the known unrelated fixture failures remain outside this validation.


## 2026-10-18 — clip-invariant rounded fills and borders

AMD Ryzen 7 7840HS, workspace release profile · area: Skia painter

**Defect.** Skia's anti-aliased rounded-rect coverage depends on the clip. A
probe (200×160 surface, 180×140 rect, radius 14) measured up to 56/255 at arc
pixels when the clip cuts the arc. A clip that contains the whole corner still
differs by ±1, because cutting a straight edge elsewhere changes the result.
`draw_rrect`, `draw_path`, stroke and `draw_drrect` all behave this way, and so
do straight fractional inner border edges (±1–2).

**Change.** `surface/painter/rounded.rs` computes each rounded fill or border
ring once, without any clip, and caches the result per geometry. Rects are at
integer device bounds.
- Each corner is rasterized from a symmetric shape twice its region's size, so
  no cut touches the arc. Pills and other shapes whose corners overlap are
  rasterized whole, up to 256×256 pixels.
- Fully covered pixels (body, integer border bands, corner interiors) form one
  `Region` drawn as a solid fill.
- Partially covered pixels go into one A8 atlas drawn with a single
  `draw_atlas` at integer offsets.
- A fractional border edge is one row or column of solid fill at scaled alpha.

Full coverage stays out of the atlas: a tinted A8 blit rounds differently from
a solid fill, and a first version that masked whole corner squares left a
1/255 seam. That version failed
`real_navigation_bar_repaints_existing_transition_state_when_theme_changes_back_to_dark`
(`[6,4,4,92]` vs `[5,4,4,92]`).

Canvas matrices other than an integer translation, and larger overlapping
shapes, use the old direct draw. Strokes go through the same ring path. The
cache is a thread-local `ByteLruCache` (512 entries, 4 MiB).

**Correctness.** `rounded_shapes_repaint_identically_under_any_clip` (fill
with mixed radii, fractional-width border, pill fill and stroke, translucent
colours, about 500 clips) requires exact equality; it fails on the old path at
the first clip. `settings_scroll_shift_matches_full_paint` is now exact
(0 differing pixels, before up to 71 with delta 55), and its tolerance is
removed. `ScrollShift::arc_rows`/`arc_columns` stay: rounded gradients,
images, clips and transformed shapes still rasterize through Skia under the
damage clip (backlog).

**Cost.** Microbenchmark: 300 translucent 80×26 radius-8 fills on a 920×900
raster, mean of 50 passes. Direct `draw_rrect` takes 0.79–0.84 ms; the final
version takes 1.23–1.24 ms. Rejected variants, measured the same way:
- one tinted A8 image per corner: 2.5 ms;
- full runs as rects in the body path: about 10% slower on appearance paint
  end to end;
- region drawn under a canvas translate: 1.23 ms;
- regions cached in device coordinates: 1.37 ms;
- region boundary path: 1.39 ms.

End to end, three alternating rounds against `d2c8e294`:

| Workload | Before | After |
| --- | --- | --- |
| `appearance_frame_cost_profile` paint only | 1.429–1.534 ms/frame | 1.419–1.459 ms/frame |
| `appearance_frame_cost_profile` resource-list scroll | 2.022–2.060 ms/frame | 2.010–2.201 ms/frame |
| `settings_scroll_frame_gate` p50 / p90 | 2.650–3.091 / 4.622–4.896 ms | 2.762–2.924 / 4.612–4.693 ms |
| `navigation_frame_cost_profile` paint only | 0.334–0.514 ms/frame | 0.496–0.505 ms/frame |

All four are within noise. This is a correctness change, not a speedup.

**Verified.** Release `mesh-core-shell`, `mesh-core-render` and
`mesh-core-elements` (parallel, 4 threads): 1447 passed, 55 failed. The failure
set matches `d2c8e294` exactly. A first full workspace run of the earlier
version differed from the baseline in the seam test above, plus LSP
`shipped_manifests_validate_cleanly`, which now passes.


## 2026-10-19 — unread service updates schedule no frame

Base tree `17224ae1` · area: shell service delivery and effect settling.
AMD Ryzen 7 7840HS, workspace release profile, `nix develop`.

**Cause.** With D1 patching and finalized memo entries, an audio update the
Appearance page does not use still cost a frame of `tree_build`. No template
expression read the changed fields, so no patch target and no service node set
existed; `handle_service_event` still requested `SCRIPT_NARROW` because effects
might derive template state from the payload. With no pending node set,
`narrow_script_update` evaluated the whole template. The reader is the hidden
`AudioPage`: its `require("mesh.audio")` proxy observes every audio payload.

**Change.** When every runtime the update dirties has complete template read
records (`template_expressions_reading_service_fields` returns `Some`) and none
reads a changed field, delivery settles effects immediately. If they write
nothing a template reads, the narrow pass is dropped and the surface stays clean:
`wants_render()` is false and the render loop schedules no frame. Effect writes
still take the binding-patch path, or the narrow path when a patch is not
possible. First payloads and runtimes without evaluated templates keep the old
conservative path. `effects_changed_templates` now persists from delivery until
the frame's tree is built, so an effect that settled early still blocks the
selective build.

**Benchmark.** `appearance_frame_cost_profile` now paints only when
`wants_render()` is true, as `Shell::render_components` does, and reports how
many updates scheduled a frame. Warmup settles the page-enter transitions. A
second loop publishes contract-valid `percent` changes that the hidden Audio
page's effect turns into bound writes. The existing loop's payload
(`volume`/`sink`) is not part of the `mesh.audio` contract, so nothing reads
it. The baseline ran the same benchmark file in a HEAD worktree.

**Measured.** Both binaries pinned to CPU 4 with `taskset -c 4`, three
interleaved runs. The desktop was in use, so absolute values sit about 2× above
the 2026-10-18 entry; compare within this table only.

| Workload | Before | After |
| --- | --- | --- |
| Appearance, 550 nodes, 920×900: 60 unrelated audio updates | 10.392–11.081 ms/update, 60/60 frames | 0.021 ms/update, 0/60 frames |
| Same: 60 hidden-page volume updates (bound effect writes, patched) | 6.673–7.551 ms/update | 6.429–7.376 ms/update |
| Same: paint only | 2.551–2.587 ms/frame | 2.139–2.921 ms/frame |
| Same: resource-list scroll | 4.041–4.414 ms/frame | 3.416–4.362 ms/frame |
| `navigation_frame_cost_profile`: audio poll (read) | 2.484–2.942 ms/frame | 2.348–3.003 ms/frame |

Only the unrelated update moves; its frame is gone, not just cheaper. The other
rows overlap. Regression `unread_audio_updates_schedule_no_frame` asserts that
no frame is scheduled; it fails at `17224ae1`. `hidden_audio_page_volume_patches_without_rebuild`
asserts a patched, non-rebuild frame whose text matches a full rebuild.

**Remaining cost of patched frames.** perf, 1,500 hidden-page volume updates
(~4.1 ms each, unpinned): `layout_dirty_node_snapshots` fingerprints every node
(~21% inclusive; `style_fingerprint` + `attributes_fingerprint` ~19% self),
Taffy incremental layout ~13% for text inside a `display: none` page, the style
animation pass ~12%, `RetainedDisplayList::update_inner` ~10%,
`validate_widget_tree` ~5%; delivery plus effect and patch evaluation ~26%.
Backlog item added.

**Verified.** Serial release `mesh-core-shell`, after versus a HEAD worktree
with its own target dir: the failure sets differ only by the new regression
(fails at HEAD) and two tests that asserted `SCRIPT_NARROW` stayed pending after
a service event. Those now assert that a frame is pending without a template
rebuild and keep their rendered-text and scoped-retained checks. HEAD has 45
serial failures, not the 27+3 recorded in STATUS.

## 2026-10-19 — CMP-13 canonical source-path cache verification

Follow-up to the 2026-10-17 rejected deep-schema-equality key experiment.
Measured the existing replacement implementation; no new cache algorithm was
introduced in this verification. Local x86_64 development host under
`nix develop`, release profile (optimization 3, thin LTO, one codegen unit),
unpinned with other desktop activity. Existing
`child_settings_resolution_workload`: one child module, one canonical source
file, 32 numeric props, 2,000 resolutions per sample, four samples per case.
Each sample compares direct uncached projection against the production
source-path cache, cleared before the sample and populated on its first lookup.
These are same-revision path comparisons, not different-build timings.

| Namespace | Direct resolution | Canonical source-path cache |
| --- | --- | --- |
| No stored overrides | 0.931–1.007 ms | 0.201–0.213 ms |
| 32 stored prop overrides | 33.104–41.630 ms | 2.296–3.784 ms |

The workload passed; no named performance gate exists for it. The focused
`child_settings_cache_refreshes_for_props_and_effective_settings` regression
also passed, covering settings replacement and source-reload invalidation.
Catalog adoption clears the cache at the shared adoption boundary. This closes
the pending replacement-key/populated-namespace measurement from October 17;
it makes no claim about complete frame latency.

## 2026-10-19 — rounded clips, gradients, images and shadows under damage

Area: CPU Skia painter. AMD Ryzen 7 7840HS, x86_64, `nix develop`, workspace
release profile (optimization 3, thin LTO, one codegen unit). Reviewed the prior
rounded-fill/border entry and rejected experiments before implementation.

**Correctness.** Rounded `PainterClip` radii were ignored, background images
did not carry their rounded boundary into painting, and retained overflow
clips contained only rectangles. Clips now carry normalized corner geometry
through affine and retained scroll scopes; point membership uses that geometry.
Overflow radii participate in the render-object clip fingerprint, so radius
changes invalidate clean descendant clip stacks. Background images install
their rounded clip explicitly.

Rounded coverage is recorded at complete intrinsic bounds in a picture shader.
A runtime shader keeps mask composition on the high-precision pipeline. The
plain bitmap shader prototype still differed by one channel value under a
one-pixel-wide clip for translucent gradients and nested image masks; it is
rejected. High-precision masking passes without a gradient raster cache, but
its repeated evaluation costs more than retaining the completed color raster.
Rounded gradients and shadows therefore retain premultiplied RGBA rasters.
Clip shaders and each effect-raster cache are bounded to 128 entries / 32 MiB
(the clip budget estimates intrinsic raster plus recorded-picture bytes).
Geometry keys omit position; color rasters include their colors. Raster
admission retains the existing 8192-pixel dimension limit and direct-draw
fallback. Existing transformed solid-fill/border fallbacks are unchanged.

**Rejected cost prototype.** Runtime-masked gradients plus tinted A8 shadow
rasters passed exact repaint tests, but four paired release samples of the
workload below took 123.347–125.813 ms for gradients against a direct reference
of 57.178–63.582 ms; A8 shadows took 98.694–101.740 ms against 16.124–29.849 ms.
That is 1.94–2.20× / 3.39–6.12× the paired reference time. Retaining color
rasters replaces this prototype.

**Final cost.** `rounded_effect_raster_cost_workload`: 920×900 CPU raster,
140 rectangles in a 10×14 grid, each 80×54 with radius 12; four paired samples,
20 full replays per sample. Gradient colors are RGBA (240,100,40,170) to
(30,100,240,220); shadows use the first color and blur radius 5. Production
caches are warmed before sampling. The reference directly draws Skia rounded
rectangles with a prepared gradient shader or the original mask-filter blur.
It is a same-process native primitive reference, not a checkout of the old
shell. Timings below are totals for 20 replays (2,800 shapes).

| Workload | Direct Skia reference | Completed color rasters |
| --- | --- | --- |
| Rounded gradients | 85.843–88.293 ms | 31.057–36.257 ms |
| Blurred shadows | 61.670–75.388 ms | 55.159–64.211 ms |

The desktop and another release build were active; compare paired paths within
each probe, not absolute timings across the prototype and final probes. No
named performance gate exists for this correctness workload. No complete-frame
speedup or cold-cache improvement is claimed.

**Verified.** Final release renderer: 297 passed / 0 failed / 42 ignored; final
debug renderer: 298 passed / 0 failed / 42 ignored. All six new exact-pixel
regressions pass, including outside-damage preservation, translucent gradients,
nested image masks, sharp/blurred shadows, retained radius changes and overflow
scrolling at scales 1, 1.25 and 2. Release interaction geometry: 10/10. Final
debug shell `settings_scroll_shift_matches_full_paint` and
`real_navigation_bar_repaints_existing_transition_state_when_theme_changes_back_to_dark`: 2/2.
Scoped rustfmt and diff whitespace checks pass. The unrelated shell and GPU
work in the shared workspace was preserved.

## 2026-10-19 — GPU presentation: Skia-GL paint and fenced dmabuf buffers

Area: renderer, Wayland presentation, shell surface targets. AMD Ryzen 7
7840HS with Radeon 780M (Hyprland's main device) and RTX 4060 Laptop,
`nix develop`, workspace release profile. Design and remaining work:
[GPU backend note](../todos/pending/2026-07-15-gpu-rendering-backend.md).

Each surface keeps a retained `SurfaceCanvas`: a CPU `PixelBuffer` or a Skia
Ganesh render target on an EGL device context matching the dmabuf feedback's
main device. Presentation copies the frame's damage into one of a 2–3 deep
ring of GL textures exported with `EGL_MESA_image_dma_buf_export`, then
imports an `EGL_ANDROID_native_fence_sync` sync file into the dmabuf as an
implicit write fence. GPU paint stays on the UI thread (painter state is
thread-local there; the scene-thread move waits for SH-11). On by default in
the CLI; `MESH_RENDER_GPU=0` or any unsupported step falls back to SHM.

**Workload.** `gpu::tests::frame_cost::gpu_frame_cost_workload` (ignored
benchmark, `--features renderer-gpu`): a 920×900 logical surface at scale 2
(1840×1800 px) with a gradient root, a 6×10 grid of rounded, bordered,
shadowed cards with text, and an 840×260 frosted panel (backdrop blur 12).
Per frame: clear and repaint one damage rect, then copy it to the buffer the
compositor reads (SHM row copy on CPU; GPU copy plus fence on GPU). 40 frames
per sample, 4 samples after a warm-up, ranges per frame. GPU samples end with
one `glFinish`, so they include GPU completion.

| Damage | CPU raster + SHM copy | AMD 780M | RTX 4060 |
| --- | --- | --- | --- |
| Full surface | 35.447–36.183 ms | 1.847–1.971 ms | 2.474–2.588 ms |
| Frosted panel (840×260) | 16.627–16.825 ms | 0.965–1.243 ms | 1.206–1.280 ms |
| Small widget (138×76) | 0.196–0.237 ms | 0.215–0.246 ms | 0.231–0.246 ms |

**Rejected: CPU wait per present.** The first version waited for the GPU
(`flush_submit_and_sync_cpu`) before attaching each buffer. Same workload,
earlier run: AMD full 4.144–4.499 ms, frosted 2.818–3.725 ms, small widget
0.473–0.786 ms (2–3× the CPU path for small damage). The imported fence
replaces it; the wait remains only as the fallback when the fence cannot be
attached (kernels before 6.0).

**Live check.** Release shell under Hyprland: `gpu present: enabled` on the
780M. Top-bar captures against `MESH_RENDER_GPU=0`: 118 of 316,800 pixels
differ by more than 4% (antialiasing); clock and counter updates presented
correctly across ring buffers.

**Verified.** `mesh-core-render` release: 297 passed (default), 306 passed with
`renderer-gpu` (`MESH_REQUIRE_GPU=1` for `gpu::`). `mesh-core-presentation`:
111 passed / 3 failed with and without `gpu`; the same 3 config tests fail at
`ef6f3c8b`. `mesh-core-shell` serial release: 866 passed / 45 failed with and
without `gpu`, failure names identical to an `ef6f3c8b` worktree. No named
gate exists yet.

## 2026-10-19 — Shared glyph pages: text on the GPU path

Area: text painter (`surface/text.rs`, `surface/glyph_pages.rs`). Same machine
and profile as the previous entry. Follows it: the GPU path shipped there made
text-dense repaints far slower than the CPU.

**Cause.** Each glyph drew from its own Skia image. On Ganesh every glyph
became a texture op with a distinct texture, and op combining is quadratic in
them: a perf profile of the text workload put 77% of samples in
`TextureOpImpl::onCombineIfPossible`. The cost was CPU-side and identical on
both GPUs.

**Change.** Rasterized glyphs up to 128 px are also copied into shared 1024²
pages (A8 masks, RGBA color glyphs; at most 4 + 2 pages, cleared together with
the glyph cache when full). Text draws use a page snapshot with a strict
source rect; a glyph placed after the latest snapshot draws from its own image
until the next text node refreshes the page, so a first frame snapshots each
dirty page at most once per text node. CPU output is unchanged: all
exact-pixel renderer and shell text tests pass.

**Workload.** `gpu_frame_cost_workload` gained a text-dense surface: 40 lines
of 81-character text at 14 px, 920×900 logical at scale 2. Per frame ranges,
4 samples × 40 frames:

| Damage | CPU raster + SHM | AMD 780M before | AMD 780M after | RTX 4060 before | RTX 4060 after |
| --- | --- | --- | --- | --- | --- |
| 40 text lines | 6.999–7.579 ms | 120.024–122.587 ms | 2.589–2.640 ms | 119.949–121.973 ms | 2.350–2.462 ms |
| One text line | 0.137–0.142 ms | 0.452–0.502 ms | 0.169–0.278 ms | 0.358–0.399 ms | 0.198–0.205 ms |
| Settings full surface | 33.960–34.676 ms | 2.639–2.918 ms | 2.282–2.573 ms | 2.251–2.300 ms | 1.951–2.026 ms |

**Verified.** Renderer release 299 passed (default) and 308 passed
(`renderer-gpu`, `MESH_REQUIRE_GPU=1`). Shell serial release with `gpu`:
866 passed / 45 failed, failure names identical to the `ef6f3c8b` baseline.
Live top-bar capture against `MESH_RENDER_GPU=0`: 147 differing pixels, all in
the clock and CPU counter. Icon images and icon-font glyphs still draw one
texture each; with tens of icons per surface the combining cost is not
measurable yet.


## 2026-10-19 — Retained interaction damage and resource completion consumers

Area: shell invalidation, render resources, hover layout and wake deadlines.
AMD Ryzen 7 7840HS, workspace release profile (thin LTO, one codegen unit),
CPU raster harnesses, desktop in use.

**Baseline first.** Two-way bindings were committed separately as `3b68fb5c`;
the pre-existing sweep inventory is `27ac2c9b`. Release profiles initially
failed to compile because a shell render test omitted the new shadow-list
field. Test-only repair `0b47dd1c` establishes the clean baseline. Before this session's
performance edits, three runs each of `navigation_hover_profile` and
`appearance_frame_cost_profile` passed. Navigation step p50 was
1.396–2.071 ms; Appearance unchanged paint requests were 1.782–1.991 ms.
The baseline test executable was retained for interleaved comparisons.

**Changes.** Interaction restyles and animation ticks preserve retained surface
pixels, allowing display-list damage to select the repaint. Ordinary unchanged
paint invalidations can also produce no damage. Explicit host `request_paint`
still invalidates pixels and clears child display lists: resource completions
can change pixels without changing a node fingerprint, including alongside
unrelated partial style damage in a promoted popup.

Icon resolution, file-icon raster, font-glyph raster and image-decode queues
retain weak subscriptions per resource key. Shared pending jobs collect every
requester; only current published results notify them. Component runtime paint
scopes include parent and child targets. Completion polling schedules only those
components, coalesces their loads, and clears their child paint-generation cache;
dropped runtimes do not remain alive through subscriptions. A completion drained
during paint remains visible to the next loop's ready-work check.

Hover rules cache layout dependencies per pseudo-state across component imports,
contributions and theme rules. Paint-only hover changes omit LAYOUT; dimensions,
fonts, custom variables and unknown declarations remain conservative. Generic
interaction updates retain their existing layout obligation. The broader split
of layout/paint style fingerprints in mixed frames remains in the backlog.

Quiet surfaces borrow their IDs while receiving window-state/resize changes;
cloning happens after the wants-render gate. Focus-grab expiry and dirty visible
targets' 50 ms callback-escape deadlines now participate in loop sleep. The
parallel session's repeat deadline and shared-Arc text-measure key edits were
left intact; its font-pack parsing change is also present in the candidate.
These batch timings do not isolate those changes from this session's work.

**Final measurements.** Three interleaved baseline/final executable runs each,
after builds and other test runs finished. Navigation: 1920 px wide bar,
25 cycles × four triggers, 100 popover opens, 400 input/frame steps. Appearance:
920×900, 550 nodes, 60 updates per loop, including hidden Audio-page binding
updates and a 240-entry resource catalog. Times below are ms per step/frame.

| Workload | Baseline | Final |
| --- | --- | --- |
| Navigation hover step p50 | 1.434–1.524 | 1.183–1.237 |
| Navigation hover step p90 | 1.621–2.231 | 1.452–1.703 |
| Appearance unchanged paint invalidation | 1.782–1.845 | 0.099–0.106 |
| Appearance hidden-page volume update | 5.022–5.331 | 4.151–4.277 |
| Appearance resource-list scroll | 2.480–2.604 | 2.631–2.770 |

The Appearance paint-only loop changes no display-list pixels: its saving is
skipping raster work on unchanged invalidations, not faster full-surface raster.
Resource-list scrolling is not improved by this batch. Unrelated audio updates
still schedule zero of 60 frames on both sides.

`resource_completion_fanout_profile`: 32 components, eight shared resource keys
requested by two components, 1,000 batches, three release runs. Coalesced repaint
requests are 2,000 versus the old broadcast's 32,000 in every run (fraction
0.0625). Gate `resource_completion_repaint_fraction` ≤ 0.0625 is registered in
`tools/check-performance` and `config/performance-baseline.tsv`. The profile
measures routing/counts, not renderer throughput; all three gate samples pass.

**Correctness.** `hover_and_transition_damage_matches_full_repaint` requires
exact equality against a fresh full-surface paint after each of 324 frames:
three hover styles (colour/radii/shadows, opacity/transform, layout), entry/exit,
transition samples and scales 1, 1.25 and 2. Paint-only hover layout and layout
fallback tests pass. Explicit parent and child repaint regressions cover pixels
outside fingerprint-derived damage. Shared image completion, nested consumer
scopes, deduplication and dropped-consumer tests pass.

Final serial release shell: 872 passed, 45 failed, 138 ignored; failure names
are exactly the clean baseline's 45, with no additions or removals. Release
renderer: 306 passed, zero failed, 43 ignored. Scheduler-focused debug run:
14 passed. Final GPU shell check, scoped rustfmt, shell syntax and diff checks
pass. Presentation debug: 111 passed, three config-fixture failures, 11 ignored;
the existing pre-change release executable reproduces those same three failures.
Full debug shell before the final parent-pixel regression: 873 passed, 43 failed,
138 ignored; both explicit-repaint regressions subsequently pass together.

Completed sweep work was removed from the backlog; mixed-frame style hashes and
render-queued effects remain. No design notes were associated with these items,
and pending-note links have no orphans.


## 2026-10-19 — Dedicated scroll follow-up after retained interaction damage

Follow-up to the retained interaction/resource consumer entry above. The
sequential Appearance profile's scroll loop was higher in the final batch, so
`settings_scroll_frame_gate` was also measured: same AMD 7840HS, release,
920×900 Appearance with 240 resource entries, 60 two-finger input frames plus
30 momentum frames at 16 ms, three interleaved runs per executable. A second
three-run comparison reverses the order and pins both executables to CPU 6.
All runs report 90 frames, 90 passes, zero restyles after the first, and pass
`settings_scroll_shifted_fraction` (0.983333–1.0, threshold ≥ 0.9).

Times are frame p50 / p90, ms:

| Sampling | Baseline | Final |
| --- | --- | --- |
| Unpinned, baseline then final | 2.198–2.498 / 4.325–4.641 | 2.461–2.626 / 4.085–4.445 |
| CPU 6 pinned, final then baseline | 2.509–2.586 / 4.609–4.913 | 2.428–2.933 / 4.606–7.066 |

Pinning and reversing the order produces both positive and negative paired
p50 differences; the final p90 is also noisy. These samples support the
structural scroll gates, not a scroll speedup claim. The higher sequential
profile scroll range remains recorded in the preceding table.

## 2026-10-19 — hover repaint and hover layout skip: measured, no step win

Change under test: commit `228ef3f5`, which stops `:hover` and transition
invalidations from setting `surface_pixels_invalid`, and drops LAYOUT from
hover-only restyles when no hovered state rule touches a layout property.

**Baseline** is HEAD with only the hover-specific lines restored
(`invalidation_requires_pixel_repaint` blocks and the old
`invalidate_interaction_restyle()` call). `cc37c6f2`, the commit before
`228ef3f5`, does not compile on its own, so it was not usable as a baseline.

Release (`cargo test -p mesh-core-shell --release -- <name> --ignored
--nocapture`), three runs each, AMD Ryzen 7 7840HS, same machine session:

| Workload | Baseline (three runs) | Candidate (three runs) |
| --- | --- | --- |
| `navigation_hover_profile` step p50 | 1.464, 1.577, 1.500 ms | 1.611, 1.450, 1.472 ms |
| `navigation_hover_profile` step p90 | 2.016, 2.888, 2.074 ms | 2.643, 1.883, 2.131 ms |
| `appearance_frame_cost_profile` paint only | 1.786, 1.702, 1.679 ms/frame | 1.675, 1.657, 1.719 ms/frame |
| `appearance_frame_cost_profile` resource-list scroll | 2.305, 2.313, 2.403 ms/frame | 2.309, 2.227, 2.319 ms/frame |
| `appearance_frame_cost_profile` hidden-page volume | 4.736, 4.030, 4.049 ms/frame | 4.137, 4.420, 3.974 ms/frame |

**Result: no measurable change.** The ranges overlap on every row. The
navigation bar is about 112 nodes, so its full-surface repaint was already
cheap, and the step time is dominated by input handling and other per-frame
work the change does not touch. The appearance profile does not send any hover,
so it could not show a hover effect in the first place.

**Parity.** These pass on the candidate: `hover_and_transition_damage_matches_full_repaint`
(1.0, 1.25 and 2.0 scale, partial damage on hover frames),
`settings_scroll_shift_matches_full_paint`,
`structural_handler_write_on_narrow_path_matches_full_rebuild_pixels`, and the
render-crate tests `sparse_hover_repaint_under_frosted_root_matches_full_repaint`,
`hover_inside_in_surface_frosted_panel_matches_full_repaint`,
`sparse_repaint_with_backdrop_damage_expansion_matches_full_repaint` and
`retained_content_scope_scroll_matches_full_paint_with_text_and_damage`.

**Failing, not caused by this change:** `animation_scoped_retained_diff_matches_full_pipeline`
(`animation.rs:1154`, `last_update_was_scoped()`). It fails on the candidate, on
the hover-reverted baseline, and at `0b47dd1c`, which predates this session. It
was not in the earlier failure list, which I could not reconcile.

**Open:** the sweep's estimate of the hover cost was too high for this
workload. A bigger hover-frame win is more likely on a larger surface such as
Settings; `appearance_frame_cost_profile` does not measure hover there.

## 2026-10-20 — SH-11 / D6 production scene-worker integration

GPU execution now uses the bounded scene worker. The UI lowers a complete Skia
picture using an explicit frame `PaintContext`; immutable raster images, icon
variants, glyph pages, backdrop shaders and tooltip settings stay pinned by the
picture. Layout and glyph preparation share the UI font database, so production
does not duplicate the entire installed font catalog into a frozen worker font
database. `FrozenFontDatabase` remains available for other consumers.

The worker owns EGL/Ganesh, retained pixels, damage copies and fenced exported
textures. Each surface has at most three exports; targets share a 512 MiB byte
budget. Only duplicated dmabuf descriptors, damage and independent release
leases cross to Wayland. Successful attachment acknowledges the scene. Removed
protocol buffers retire their textures rather than falsely releasing storage
still held by the compositor. Old releases cannot unlock newly leased textures.
Errors retain the existing full-repaint SHM fallback. The production queue
admits 64 surface incarnations; idle workers block on a condition variable.

Presentation currently waits for worker completion. This moves GPU ownership,
but does not pipeline frame N raster with frame N+1 scripts. Full immutable
recording also removes the GPU path's in-place scroll shift; damage replay is
still partial. Pipelining and narrower recording remain backlog work. The
rejected-experiments table was checked before implementation.

**Measurement:** `gpu_scene_handoff_profile`, workspace release (thin LTO,
one codegen unit), Ryzen 7 7840HS, desktop in use. A synthetic Settings-like
920×900 logical surface at scale 2 (1840×1800 pixels), with frosted/gradient
cards; full damage, one 840×260 frosted panel, or one 138×76 widget. Three
alternating samples per side after one warm-up, 20 frames/sample. Both paths
include GPU completion: direct production painter + retained-to-dmabuf copy,
versus complete UI preparation + queue/wait + worker damage replay/copy.
These are per-frame ranges, not an idle or whole-shell responsiveness claim.

| GPU / damage | Direct | Scene worker including preparation | UI preparation alone |
| --- | --- | --- | --- |
| RTX 4060 Laptop / full | 2.493–2.892 ms | 2.803–2.998 ms | 0.415–0.446 ms |
| RTX 4060 Laptop / frosted | 1.181–1.234 ms | 1.707–1.869 ms | 0.348–0.405 ms |
| RTX 4060 Laptop / widget | 0.238–0.311 ms | 1.064–1.449 ms | 0.390–0.553 ms |
| AMD 780M / full | 4.162–4.570 ms | 4.157–4.377 ms | 0.504–0.622 ms |
| AMD 780M / frosted | 2.299–3.038 ms | 2.813–3.065 ms | 0.455–0.523 ms |
| AMD 780M / widget | 0.450–0.546 ms | 1.315–1.462 ms | 0.363–0.404 ms |

Small partial frames regress under the synchronous complete-recording path;
this is accepted ownership infrastructure, not a universal speedup. There is
no relative speed gate for this migration; D9 workload gates remain separate.

**Verified:** debug renderer suite 318 passed / 13 ignored, presentation suite
112 passed. Recorded GPU scenes are compared against direct GPU and CPU panel,
icon-grid and effect scenes. Tests cover immutable source lifetime, disjoint
damage, queue bounds/coalescing, failure recovery, leases and shutdown. A new
production component scene/raster byte comparison passes at scales 1, 1.25 and
2 across repeated frames. Required-GPU live compositor presentation passed six
frames on the current Hyprland session, including release and teardown; NVIDIA
as compositor main device remains untested. Full shell comparison is recorded
in the monthly log when complete.

## 2026-10-20 — D9 CPU workload budgets

Six absolute workload ceilings now run in a dedicated CI job and the full
performance runner. `tools/check-performance --workloads-only` builds one
release shell test binary using Cargo artifact metadata, then launches each
workload in a fresh process. Missing, duplicate, invalid and over-budget
measurements fail, as do missing budgets, failed builds, missing test binaries
and failed workload assertions. Python is declared in the Nix environment.

The service workload checks changing volume tooltips, hover requires rendered
state changes, popovers must produce child pixels, theme modes must change
pixels, and scroll retains its one-pass/no repeated restyle/shift assertions.
Idle models three 120-second reload-maintenance traces and checks the actual
scheduler sleep deadline. It bounds maintenance wakeups, not all OS wakeups.
CPU raster and GPU presentation budgets remain distinct; GPU gates stay in the
renderer backlog. The shared direction note remains linked for unfinished D4.

**Measured:** workspace release, thin LTO, one codegen unit, Ryzen 7 7840HS,
CPU raster at scale 1. Navigation is 1920×40; Settings Appearance is 920×900,
with 240 icon-theme and 240 font descriptors, bounded to 166 retained nodes.
Per sample: 64 audio deliveries, 64 crossings between two navigation controls,
12 theme-popover first paints, 24 dark/light switches, and 60 finger frames plus
30 momentum ticks. Three samples use the same compiled binary, each workload
in a fresh process: the first through the complete gate command, two repeated
direct test-binary runs. The table reports ranges of p90 milliseconds, except
idle, which is wakeups/minute. Every sample is below its ceiling.

| Metric | Three-sample range | Ceiling |
| --- | --- | --- |
| `d9_hover_p90_ms` | 1.113–1.323 | 16.667 |
| `d9_idle_wakeups_per_minute` | 30.000–30.000 | 30.000 |
| `d9_popover_open_p90_ms` | 3.435–6.427 | 100.000 |
| `d9_scroll_p90_ms` | 2.973–4.603 | 16.667 |
| `d9_service_update_p90_ms` | 1.986–2.182 | 16.667 |
| `d9_theme_switch_p90_ms` | 12.184–13.592 | 100.000 |

These establish initial regression budgets; production execution paths are
unchanged. Theme timing excludes file loading/settings persistence; popover
timing includes child allocation/raster but excludes compositor presentation.

**Validation:** all five workload tests (six metrics) pass; four runner tests
cover valid output, harness-prefixed output and rejection paths. The runner
tests also pass with Python from the updated Nix environment. Shell syntax and
`git diff --check` pass. A shared-process prototype failed the idle deadline
assertion after raster tests left resource work pending; separate workload
processes resolve that contamination while retaining one compiled binary.


## 2026-10-20 — K: parallel CPU raster across surfaces

Area: shell frame loop, CPU raster canvas. AMD Ryzen 7 7840HS (16 threads),
`nix develop`, workspace release profile. Removed the "parallelize paint across
surfaces" backlog item.

`render_components` now runs in three phases. Phase 1 (serial, VM-bound) is
unchanged up to paint, except that when two or more components want to render,
each parent `RasterCanvas` records its damage-clipped paint into a Skia picture
instead of rasterizing. Phase 2 replays every surface's pictures into its own
`PixelBuffer` on the rayon pool. Phase 3 presents each parent and reconciles its
children in the original order. Pictures pin their images and glyph pages, so
replay needs none of the painter's thread-local caches — this replaces the
original plan of running `paint_pixel_regions` itself on workers. Any pixel
read (scroll shift, debug overlay, SHM copy, dev window) replays pending
pictures first. Child popups and the SHM copy remain serial (new backlog line).

**Workload.** `gpu::tests::frame_cost::parallel_cpu_raster_profile` (ignored,
`--features renderer-gpu`; CPU only): three 920×900 logical surfaces at scale 2
(1840×1800 px) from the frame-cost scenes, 40 frames × 4 samples after warm-up,
two runs on the rayon pool, per-frame ranges. "Full" repaints all three surfaces (cards scene,
40 text lines, cards scene). "Partial" damages the 840×260 frosted panel, one
text line and a 138×76 widget, so one surface dominates.

| Frame | Serial raster | Record (UI thread) | Record + parallel replay |
| --- | --- | --- | --- |
| Full, 3 surfaces | 74.783–76.111 ms | 1.312–1.655 ms | 39.216–40.579 ms (1.84–1.94x) |
| Partial, 3 surfaces | 16.789–17.287 ms | 0.276–0.426 ms | 16.458–16.871 ms |
| One surface, frosted panel | 16.204–16.648 ms direct | — | 16.242–16.508 ms record + inline replay |

Gains are bounded by the largest surface in the frame. A lone painting
surface keeps the direct path (nothing to overlap), although recording
measured cost-neutral there.

**Rejected:** replaying on `std::thread::scope` threads spawned per frame (three
runs) cost 1.3–1.6 ms on the partial frame (18.075–19.090 ms vs 16.687–18.625 ms serial),
consistent with Skia's blur scratch allocations faulting in fresh threads'
malloc arenas. The persistent rayon pool removes that penalty.

**Verified.** Release: render lib 310 passed, presentation 112 passed, three
new canvas tests (replay matches direct raster pixel for pixel, ordered
replays over retained pixels, shift after recorded paint) and two shell tests
(multi-surface frames defer and present replayed pixels; a lone surface
paints in place). Shell lib: 42 failures before and after, identical names,
diffed against a path-limited stash of this change.


## 2026-10-20 — GPU bitmap residency and hardware workload gates

Area: Skia scene preparation, bitmap pages, GPU worker and performance CI.

Small scene images, raster icons and icon-font masks now share immutable
1024-wide RGBA/A8 pages through the existing glyph-page allocator. Cells up to
128×128 pixels use strict source rectangles; new cells use their original image
until the next scene-boundary snapshot. Full atlases preserve existing cells
and cache overflow as standalone images. Resource revisions reset the atlas;
submitted pictures keep their snapshots. CPU raster keeps its original images,
and text keeps its existing shared glyph pages.

Prepared scenes carry deduplicated image identities. The GPU worker retains up
to 2,048 / 64 MiB, conservatively charged at four bytes/pixel, and sets Ganesh's
cache allowance to admitted target bytes plus 64 MiB. Ganesh owns the actual
cached uploads and may evict under pressure. No context-bound image crosses the
UI/worker boundary. The target admission budget remains 512 MiB; the small-asset
atlas has at most two color/four mask pages and 16 MiB of source identities.

**Gates.** `tools/check-gpu-performance` runs exact release tests
`gpu_workload_visual_match_gate` and `gpu_workload_frame_cost_gate` with
`MESH_REQUIRE_GPU=1`. Missing GPU/export support and zero selected tests fail.
Visual comparisons read the actual exported slot against CPU raster and direct
GPU paint, including full, large partial and small partial damage. Recorded vs
direct GPU permits 0.1% of pixels above delta 2 / worst delta 3; CPU/GPU Settings
permits 10% / 40 for blur/coverage, while text and assets permit 1% / 4. Measured
Settings CPU/GPU differences: 241,964–250,576 / 3,312,000 pixels above delta 2,
worst 33; text and assets have zero pixels above delta 2, worst 2. Both GPUs pass.

Frame gates include complete UI preparation, worker handoff, retained paint,
dmabuf copy/fence submission and GPU completion, excluding compositor import and
scanout. Three samples of 20 frames follow four warm-ups. Both worst sample mean
and individual-frame p90 must stay below 16.67 ms for full Settings/text/assets,
12 ms for frosted-panel/widget/text-line damage. Test-only GLES hooks must first
observe bitmap transfers, then observe **zero additional transfers on warm
frames**; resource identities must also remain stable. Hooks are absent from
production. GPU CI uses `[self-hosted, linux, mesh-gpu]` when repository variable
`MESH_GPU_RUNNER=enabled`; regular hosted CPU jobs do not simulate GPU budgets.

**Measured.** Workspace release, AMD Radeon 780M (Mesa radeonsi, LLVM 21.1.7,
Linux 6.12.93) and NVIDIA RTX 4060 Laptop. 920×900 logical at scale 2,
1840×1800 pixels. Settings is 60 rounded, shadowed cards plus a frosted panel;
text is 40 lines; assets are 256 visible image/icon instances from 128 distinct
translucent PNGs plus eight text lines. Three interleaved baseline/candidate
runs per GPU, each with three 20-frame samples. Baseline uses the same recording,
resource collector, transfer probes and completion wait, disabling only bitmap
paging and explicit identity/cache-headroom policy. It is a controlled policy
comparison, not a checkout of the pre-change shell. Ranges below span all nine
sample means, milliseconds per completed frame:

| Workload | NVIDIA automatic | NVIDIA resident | AMD automatic | AMD resident |
| --- | --- | --- | --- | --- |
| Settings full | 2.416–4.570 | 3.171–4.323 | 4.378–5.164 | 4.500–5.108 |
| Frosted panel, 840×260 logical | 1.462–2.343 | 1.685–2.557 | 2.854–3.436 | 2.887–3.315 |
| Widget, 138×76 logical | 0.897–1.551 | 0.968–1.687 | 1.426–1.914 | 1.441–1.734 |
| Text full | 2.559–4.304 | 2.525–3.637 | 4.178–5.727 | 4.429–5.738 |
| Text line, 880×20 logical | 0.819–1.315 | 0.916–1.275 | 1.263–1.576 | 1.244–1.880 |
| 256 image/icon instances | 3.830–6.480 | 1.642–2.522 | 6.258–7.092 | 2.755–3.365 |

The texture-dense workload improves; the other ranges overlap and establish no
general speedup. Maximum candidate frame p90 across these runs is 7.633 ms.
All warm samples make zero additional observed GLES bitmap transfers.
The earlier 80-instance / 16-source probe also had overlapping ranges (AMD
1.992–2.370 → 1.955–2.455 ms; NVIDIA 1.026–1.695 → 1.387–1.750 ms), motivating
the denser canonical workload rather than a claim about small icon grids.

**Rejected correctness prototype.** Retaining aliases returned by
`SkImages::TextureFromImage` does not pin the raster playback upload: repeated
conversions returned different backend textures in the explicit identity test.
The implementation was discarded before timing. Residency instead preserves
raster/page identity and uses Ganesh's existing cached replay uploads. This API
explicitly uses an uncached texture policy in
[Skia's implementation](https://raw.githubusercontent.com/google/skia/main/src/gpu/ganesh/image/SkImage_GaneshFactories.cpp).

**Verified.** Required-GPU renderer release suite: 324 passed, 17 ignored,
zero failures. Both hardware gates pass on both devices, including exported-slot
visual parity. All six runner failure-path tests pass; shell `cargo check` with
`gpu`, scoped rustfmt, shell syntax and diff whitespace checks pass. Atlas
coverage includes exact RGBA/mask pixels, immutable retired snapshots, shared
identity, bounded overflow and CPU fallback. The completed GPU backend design
note is removed; current ownership and gate operation live in
`docs/renderer-ownership.md` and `docs/performance-profiling.md`.

**Next.** GPU presentation still waits for render-worker completion. Frame-N /
frame-N+1 pipelining and Wave 5 in-surface blur remain separate backlog work.


## 2026-10-20 — live glass session: backdrop preparation, shared custom properties, animation-scoped retained updates

`working tree` · area: liquid-glass backdrop source, style resolution, retained-tree invalidation

**Method.** Three live `tools/profile-shell session` captures of the `glass`
profile (Hyprland, AMD 780M, eDP 2880×1800 at scale 1, GPU scene worker
enabled, `profiling` build), each driven by the same IPC script: 8 s idle,
six `@mesh/glass-dashboard` toggles, four `@mesh/glass-wallpapers` toggles and
four `@mesh/settings` toggles, 1.5 s apart. Captures are
`profiles/session/20261020-172800` (before), `-182153` (fixes 1 and 2) and
`-191017` (all three). Each is one run, so live numbers are indicative; the
offline profiles below carry the repeated measurements.

**Finding.** Before: opening the dashboard took 150–520 ms per frame. One
448 ms paint traversal was CPU Skia box blur and bilinear sampling inside
`BackdropSource::prepared` (11.5% of all shell samples in the capture). The
glass theme uses nine `backdrop-filter` blur radii (0, 5, 8, 12, 14, 16, 20,
22, 24 px) against a four-entry cache of full-output copies, so painting the
dashboard re-blurred the 2880×1800 wallpaper several times per frame. The
next hotspot was the custom-property map. Each node cloned its parent's
`HashMap<String, StyleValue>` twice, into a scratch map and back, and then
sorted and byte-hashed it twice for paint and style fingerprints:
`paint_variables_fingerprint` 6.2%, `style_fingerprint` 7.4% and map clone
5.9%. The glass bar spent 4.0 ms restyle plus 6.1 ms layout (means) on each
one-second clock tick.

**1. Backdrop preparation.** Blurred copies are prepared at a power-of-two
downsample `f <= sigma / 2` (cap 8) and scaled back up in the refraction
shader's local matrix. The cover-fit is computed in output coordinates under
an exact copy/output canvas scale, so rounding the copy size up cannot shift
the image. The cache is bounded at 96 MiB instead of four entries. The source
builds its mipmaps once at decode. `backdrop_prepare_profile` (release,
synthetic 3840×2160 source, 2880×1800 output, all nine radii cold, three
runs): 1.207–1.261 s before, 0.449–0.504 s after. Warm frames no longer
re-blur at all: the nine radii stay resident
(`prepared_cache_keeps_every_glass_theme_radius`). Fidelity is checked
against a full-resolution blur on hard 8 px bands (the worst case, at the
blur cutoff): max channel error 9/13/16 and mean 2.7/4.3/2.6 at blur
8/20/48 px. Ganesh's own blur downsamples further.

*Rejected:* subtracting the resampling variance (`f^2 / 4`) from the copy's
sigma made blur 8 worse (max 9 → 14, mean 2.7 → 3.6). The residual error
follows the image derivative, which is Skia's box-blur approximation at a
different sigma, not over-blur.

**2. Shared custom properties.** `ComputedStyle::custom_properties` is now
`CustomProperties`: an `Arc`-shared immutable map with its order-independent
fingerprint computed once. Resolution uses a copy-on-write `VariableScope`
that keeps the parent's map until a declaration changes an entry (an equal
re-declaration does not copy). `paint_variables_fingerprint` returns the
stored hash. D9 theme switch is neutral (twelve interleaved runs, desk
theme): p50 7.86–10.01 ms before, 8.89–10.50 ms after.

**3. Animation-scoped retained updates.** Animation-sampled nodes were
recorded both as dirty nodes and as dirty roots. The roots re-fingerprinted
each animated node's whole subtree, and an animated tree root forced a full
`update()`. They are now dirty nodes only. The sampling pass reports every
node whose own sample changed, and the scoped update re-checks every
descendant's layout fingerprint.
`animated_ancestor_scoped_update_leaves_nothing_for_a_full_update` runs a full
update after each scoped frame for opacity, transform, colour, padding and
width transitions and requires zero leftover dirt. With animated nodes
removed from the dirty-node set too, it reports seven missed style changes.
Layout-affecting transitions still take the full update path.
`glass_dock_hover_animation_profile` (release, 2880×180, 10 dock tiles and
150 launcher apps, 1,879 nodes, paints gated on `wants_render`, first run =
the 560 ms `dock-in` entrance, three runs): `render_object_sync` per painted
frame 2.1–2.9 ms before, 0.25–0.35 ms after. The entrance painted 27–35 frames
before and 42–44 after. With 0 launcher apps (199 nodes) it was 0.23–0.56 ms
before, so the closed launcher's 1,680 nodes were the cost.

**Live, per surface, `total_surface_render`** (before → fixes 1+2 → all
three, single runs):

| Surface | Mean | p90 |
| --- | --- | --- |
| Dashboard | 35.7 → 24.0 → 11.0 ms | 59.3 → 76.0 → 28.7 ms |
| Glass bar | 35.7 → 76.2 → 63.8 ms (startup frame dominated) | 41.2 → 71.8 → 35.1 ms |
| Wallpaper picker | 74.2 → 47.7 → 14.2 ms | 198.8 → 148.6 → 74.5 ms |
| Settings | 73.8 → 49.4 → 29.6 ms | 313.1 → 87.7 → 49.3 ms |

Glass-bar stage means: restyle 4.04 → 0.31 → 0.28 ms, layout 6.12 → 2.41 →
1.28 ms. Dashboard paint traversal max 448 → 73 ms after fix 1.

**Gaps found.** The D9 gates run the desk navigation bar and pass by a wide
margin on both sides (hover p90 1.00–1.05 ms), so they do not exercise glass
surfaces. The style-animation pass still walks the whole tree and samples
`AnimatableStyle` up to four times per node; it was 13% of the dashboard phase
after fixes 1 and 2. A closed `<popover>`'s content stays in the parent tree
(1,680 launcher nodes). Runtime style diagnostics re-resolve every style-dirty
node with diagnostics after each retained update (about 6%). First opens still
cost 100–160 ms (dashboard `tree_build` plus first GPU frame). New backlog
lines cover these.

**Verified.** Release: elements lib 296 passed on both sides. Render lib 313 →
316 passed (three new backdrop tests). Shell lib 899 passed / 42 failed on
both sides with identical failure names, diffed against a `HEAD` worktree.
D9 workloads pass on both sides. Profiles: `backdrop_prepare_profile`,
`glass_bar_clock_tick_profile`, `glass_dock_hover_animation_profile`
(ignored, release-only).

## 2026-10-20 — glass D9 workload gates

`tools/check-performance` now runs three glass workloads beside the desk-bar
D9 gates (`real_surfaces/glass.rs`, violet-glass theme with glass-material,
CPU raster at scale 1). Three release runs on the development machine:

| Metric | Workload | p90 | Ceiling |
| --- | --- | --- | --- |
| `d9_glass_dashboard_open_p90_ms` | 12 dashboard mounts + system/media/weather payloads + first 1920×1080 raster | 16.9–27.5 ms (p50 13.2–22.4) | 100 ms |
| `d9_glass_dock_frame_p90_ms` | dock, 10 pinned / 150 installed apps, 2880×180, 180 steps, 55–66 requested frames | 6.5–8.4 ms (p50 2.6–2.9) | 16.667 ms |
| `d9_glass_clock_tick_p90_ms` | 60 glass-bar clock ticks, 2880×100 | 1.25–1.79 ms (p50 1.0–1.6) | 16.667 ms |

The test dashboard open is far below the 100–160 ms live first open, which
adds the GPU first frame and a real backdrop. It gates the tree-build part.

**Workload bug fixed.** `glass_bar_clock_tick_profile` drove ticks at
`start + 1001 ms × n`, which ran ahead of real time. `task.sleep` re-queues
from `Instant::now()`, so `run_due_tasks` kept re-running the clock task
until real time caught up. The profile's per-tick wall times were ~1,001 ms,
and its stage records summed many task re-runs per tick; the live glass-bar
stage means in the entry above came from the running shell and are unaffected.
Both the profile and the gate now tick at the component's next task
deadline. The module compile step moved into a shared `GlassCatalog`.

## 2026-10-21 — skip closed popover subtrees in per-frame passes

A promoted popover wrapper whose `<popover>` is closed, and is neither in
`entering_child_keys` nor `closing_child_keys`, is now *dormant*
(`is_dormant_popover_wrapper`). The style-animation pass and the
previous-visual-style snapshot skip dormant subtrees, and child-surface
request collection stops at any closed `<popover>`. The subtree is still
built, restyled and laid out, so opening needs no rebuild. A popover becomes
non-dormant as soon as the shell marks it closing, so its exit transition
starts from the resting style kept in the last tree
(`closed_popover_subtree_is_skipped_until_it_opens_or_exits`).

Before, perf on `glass_dock_hover_animation_profile` (150 launcher apps,
1,879 nodes) put `apply_style_animations_to_node` at 23% inclusive and
`collect_child_surface_requests_with_diagnostics` at 2.7%. The hover-step
time was outside the profiled stages.

Release, dock 2880×180, 10 pinned / 150 installed apps:

| Measure | Before | After |
| --- | --- | --- |
| `glass_dock_hover_animation_profile` warm-run p90 (runs 1–2) | 2.41–2.57 ms (one run) | 0.81–0.88 ms (three runs) |
| `d9_glass_dock_frame_p90_ms` | 6.5–8.4 ms (three runs) | 3.4–4.7 ms (three runs) |

The D9 dock workload paints 82–107 frames instead of 55–66: frames finish
sooner, so the wall-clock transitions are sampled more often. Dashboard open
and clock tick are unaffected (17.1–25.3 ms and 0.95–2.5 ms p90). Retained-tree
annotation, fingerprinting and validation still walk dormant subtrees. They
were each at most 2.4% after this change.

Verified: release shell lib 900 passed / 42 failed on both sides with
identical failure names (stashed baseline).

## 2026-10-21 — held animations sleep until their next visible change

`wants_render` used to stay true for as long as any transition or keyframe
animation was live. A `steps()` plateau, a transition delay or an infinite
stepped loop (a blinking caret) therefore repainted identical pixels every
vsync. `ActiveTransition::next_change` and `ActiveKeyframeAnimation::next_change`
now report `NextChange::{EveryFrame, At(t), Never}`: a delay holds until it
ends, and a `steps()` easing holds until its next interval boundary. A keyframe
rule holds only if every segment easing is `steps()` with at most 120
intervals; the boundary set covers every stop pair, so the reported time may
be early but never late. When every live animation holds, the component stores
`animation_hold` instead of raising dirt. `wants_render` is false until the
hold ends, `next_tick_deadline` wakes the loop at that instant, and the tick
(or any paint) raises the stored dirt.

Measured with a 60 Hz test loop over 3 s (release) on a 1000 ms `steps(1)
infinite` blink: 7 paints, two of them the initial paint and its follow-up.
Before, `wants_render` was true on every iteration of the same loop (~180
paints), by construction.

Payoff for scoping the style-animation pass to restyled and animating nodes,
measured before deciding: after the dormant-popover change it is 3.1% of
`d9_glass_bar_clock_tick` and 3.8% of the new `glass_dashboard_spectrum_profile`
(151 nodes, 32-bar visualizer update per frame; 3.2–3.5 ms mean, with the
Player component's per-frame rebuild at 1.1 ms). The backlog line is kept as
low payoff.

Verified: animation crate 46 passed; release shell lib 903 passed / 42 failed,
with the same failure names as the stashed baseline.

## 2026-10-21 — P1 typed node state and property vocabulary

Release, `cargo test -p mesh-core-shell --release --lib -- --ignored --exact
…glass_dashboard_spectrum_profile …glass_dock_hover_animation_profile`, three
invocations per tree (each prints three runs), same machine, before = `3e441284`,
after = `8b7053c6`.

| Workload | Before | After |
| --- | --- | --- |
| `glass_dashboard_spectrum_profile` (151 nodes, 1920×1080, 120 frames) mean | 3.17–3.29 ms | 2.94–3.04 ms |
| same, p90 | 3.29–3.62 ms | 3.03–3.40 ms |
| `glass_dock_hover_animation_profile` (2880×180, 60 frames) run 1 p50 / p90 | 0.645–0.649 / 0.877–0.882 ms | 0.501–0.506 / 0.715–0.720 ms |
| same, run 0 (first hover) mean | 3.56–3.60 ms | 3.43–3.52 ms |

About 7% on the dashboard and 18% on steady dock hover, in line with the
design note's ~1.2× estimate for removing string attribute handling. Frame cost
still scales with tree size × passes; the payoff the note expects comes from P2
(one dirty set fed by these change classes), not from this step.

## 2026-10-21 — P2 animation dirty-set prototype; large-factor exit not met

`working tree` (baseline `ef0f45d8`) · area: frame invalidation and animation sampling

`FrameDirty` coalesces typed binding writes, interaction annotation changes and
animation property buckets by NodeId. Geometry-preserving animation-only frames
sample registered transition/keyframe nodes via the immutable frame snapshot's
child paths, capture previous styles only for those nodes, and update retained
snapshots through the same indexed paths. Layout, structural, entrance/exit and
interaction-restyle frames retain their conservative paths. Per-node render
fingerprints still select damage; full-tree discovery has **not** been retired
from the rest of the pipeline. Existing semantic capture and display-list
consumers receive the retained dirty IDs as before.

**Measured.** AMD Ryzen 7 7840HS, release with thin LTO and one codegen unit,
CPU Skia raster, pinned to CPU 2. Three alternating before/after invocations of
each exact ignored test, each printing three runs. Commands: build with
`cargo test -p mesh-core-shell --release --lib`; run the resulting test binary
under `taskset -c 2` with `--ignored --exact --nocapture --test-threads=1` and
`shell::component::tests::integration::real_surfaces::glass::` followed by
`glass_dock_hover_animation_profile` or `glass_dashboard_spectrum_profile`.

| Workload / statistic | Before | Prototype |
| --- | --- | --- |
| Dock: 10 pinned / 150 installed apps, 1,879 nodes, 2880×180, 60 steps; first-hover run 0 mean | 3.674–3.974 ms | 3.695–3.854 ms |
| Same, steady-hover run 1 p50 | 0.502–0.557 ms | 0.380–0.404 ms |
| Same, steady-hover run 1 p90 | 0.727–1.891 ms | 0.753–0.883 ms |
| Dashboard: 151 nodes, 32 spectrum values per update, 1920×1080, 120 frames/run; mean across all nine runs | 3.751–4.283 ms | 3.762–4.479 ms |
| Same, p90 | 5.282–6.749 ms | 5.563–7.034 ms |

Dock run 2 contains mostly steps that do not request a paint, so it is not used
as the steady-frame result. No large-factor timing improvement is established:
dock p90 and dashboard ranges overlap, and dashboard's upper range increases.
These are CPU fixtures, not a substitute for P0's live compositor gate.

**Why the exit failed / expansion withheld.** Spectrum updates still rebuild
Player and therefore never use the animation-only scope. Dashboard tree-build
cost is 1.228–1.416 ms/frame before versus 1.229–1.457 ms after; display-list
update is 0.313–0.392 versus 0.307–0.421 ms. Explicit layout propagation,
selector-dependent restyle scopes, remaining annotation/semantic work and
child-surface requests are still missing from the shared invalidation model.
Even sparse semantic ancestors aggregate clean child text. Indexed sampling
and retained lookup alone cannot remove those costs. Retain the tested
prototype as groundwork; P2 remains open and no broader pass conversion is
claimed. Reassess the dashboard's structural list path alongside P3 before
expecting the full exit result.

**Verified.** `animation_frame_visits_registered_nodes_and_full_diff_finds_no_omissions`
uses one animated leaf beside 1,024 clean siblings: each sampled frame visits
one animation node and selects at most three retained nodes (including semantic
ancestors). A subsequent full fingerprint/diff finds no missed changes. This
is a structural count for these two stages, not an all-pass proportionality
claim. Typed-write coalescing/no-op coverage passes (elements: 1 passed).
All six ignored glass workloads pass. Release serial shell filter `animation`:
baseline 50 passed / 3 failed / 5 ignored; prototype 51 passed / the same 3
failed / 5 ignored. Filter `invalidation`: both 70 passed / the same 3 failed /
1 ignored, including the animated-ancestor full-diff check and binding rollback
coverage. Existing failure names across those filters are
`animation_only_tick_uses_scoped_retained_fingerprinting`,
`external_invalidation_cancels_animation_only_retained_scope`,
`smooth_scroll_animation_uses_scoped_retained_fingerprinting`,
`paint_only_scroll_uses_scoped_retained_fingerprinting`, and
`phase26_real_surface_baseline_emits_canonical_proof_measurements`.

## 2026-10-21 — P0 per-pass node-visit counters; first glass visit profile

`working tree` (baseline `ef0f45d8`) · area: profiling instrumentation

Opt-in thread-local frame counters (`mesh_core_elements::frame_work`) count
visits in the named traversal functions of style, layout (including fit sizing
and descendant extents), animation, semantics, validation, annotation, retained
updates and display lists; child-surface requests report as separate samples.
Counts reach `ProfilingInvalidationSnapshot::node_visits`, session logs and
`profile-report`. Definitions and limits:
[performance profiling](../../docs/performance-profiling.md#node-visit-accounting).
Counter isolation tests (unwinding, worker threads) pass: 3 passed.
`tools/check-performance` runs the animation structural gate on the exported
counts (release: 1 passed). The live replay gate is still open (P0 backlog line).

**First visit profile** (release, glass fixtures, profiling enabled; counts are
deterministic, so one run each). Means per measured paint:

| Pass | Dock first hover (1,879 nodes, 60 paints) | Dock steady hover (50 paints) | Dashboard spectrum (151 nodes, 120 paints) |
| --- | --- | --- | --- |
| `annotation` | 1,879 | 1,879 | 151 |
| `validation` | 374 | 0 | 1,657 |
| `restyle_scan` / `style_resolve` | 313 / 64 | 376 / 0 | 59 / 137 |
| `retained_discovery` | 282 | 376 | 151 |
| `display_ancestors` | 1,437 | 0.1 | 57 |
| `layout_extents` / `layout_fit` | 131 / 31 | 0 / 0 | 763 / 151 |
| `accessibility_normalize` | 68 | 0 | 567 |
| `animation_sample` | 13.5 | 14.2 | 151 |

Findings: steady dock hover still annotates the whole tree every paint and
scans ~20% of it for restyle and retained discovery while sampling ~14 nodes.
Dashboard spectrum frames touch every node in every pass because Player
rebuilds; validation visits ~11× and descendant extents ~5× the node count per
paint, and semantic normalization ~3.8×. These are the next P2 scope targets
(annotation, validation, extents) and confirm the P3 keyed-list need.

Release serial filter `profiling`: 44 passed / 2 failed. Both failures exist at
`ef0f45d8`: `phase26_real_surface_baseline_emits_canonical_proof_measurements`
(known) and `profiling_snapshot_groups_backend_stage_proof_under_expected_provider_identity`
(missing `PollUpdate` stage; fails deterministically on baseline and working tree).

## 2026-10-21 — P2 step 1: interaction frames scoped by snapshot paths

`working tree` (baseline `df98fcc9`) · area: annotation, interaction restyle, retained update

**Measured shape first.** The P0 dock means hid the frame classes. Per painted
frame, a hover change (one step in six) visited annotation 1,879, restyle scan
1,878 and retained discovery 1,879. Animation-only frames visited annotation
1,879 and otherwise only sampled nodes. The "376 per paint" means were
1,879 / 5.

**Change.** No selector-dependents index was built. The selector subset rejects
combinators and `:has()`, so only inherited values propagate a state change
(design: P2 step 1 in the
[pipeline note](../todos/pending/2026-10-21-change-proportional-pipeline.md)).
Retained frames whose overflow extents are current diff the stored
`RuntimeAnnotationInputs`. They project only changed nodes and scroll
containers through the last frame snapshot's paths; this replaces the
scroll-only walk. Restyle reaches its targets by path and descends only while
inherited values change. Semantic normalization and the retained update
consume the exact restyled set; a frame that ran layout keeps the conservative
discovery.

**Latent bug fixed.** The targeted restyle resolved a synthetic surface root's
children with no parent context, while the full restyle passes the root's
style. After any hover, descendants lost the root's inherited color and fonts
(the hover gate saw color 255 → 192) until the next full restyle. Both
targeted paths now pass the root context. The gate checks rebuild parity.

**Visits** (release glass dock, 1,879 nodes, steady hover, per painted frame):

| Pass | Hover change before → after | Animation-only before → after |
| --- | --- | --- |
| `annotation` | 1,879 → 14 | 1,879 → 8 |
| `restyle_scan` | 1,878 → 12 | 0 → 0 |
| `retained_discovery` | 1,879 → 0 | 0 → 0 |
| `retained_lookup` / `retained_sync` | 0 / 19 → 9 / 5 | 36 / 9 → 3 / 3 |

**Timing.** AMD Ryzen 7 7840HS, release (thin LTO, one codegen unit), CPU Skia
raster, `taskset -c 2`; three alternating before/after invocations of
`glass_dock_hover_animation_profile` (10 pinned / 150 installed apps,
2880×180, 60 steps per run). Whole-run percentiles are not comparable: the
shelf's 560 ms wall-clock `dock-in` entrance spans more steps when frames are
faster. After-build run 1 has 1–9 entrance frames at 2.1–2.6 ms
(`display_ancestors` 1,834, unscoped), and the baseline's slower frames finish
the entrance within run 0. The whole-run run-1 p90 therefore rose from
0.725–0.769 to 2.105–2.269 ms. Painted frames in runs 1–2, classified by
visit signature with the same test-side instrumentation in both binaries:

| Frame class | Before p50 / p90 | After p50 / p90 |
| --- | --- | --- |
| Hover change | 0.724–0.740 / 0.762–0.817 ms | 0.256–0.297 / 0.285–0.524 ms |
| Animation only | 0.385–0.388 / 0.404–0.427 ms | 0.159–0.164 / 0.176–0.205 ms |

About 2.5× on both steady classes. The dashboard does not take this path
(Player rebuilds every update). Its mean across the same alternation was
2.973–3.090 ms before and 3.005–3.036 ms after, which overlap.

**Verified.** New gate `hover_frame_visits_scale_with_the_hovered_item_not_the_tree`
(added to `tools/check-performance`) uses 16 and 1,024 clean siblings. Equal
counts at both sizes, zero discovery, full-diff, twin pixel/style parity and
rebuild parity all pass. The animation gate now also asserts zero annotation
and restyle-scan visits. Elements: 300 passed / 7 ignored. Debug serial
`mesh-core-shell --lib`: baseline 905 passed / 40 failed / 30 ignored; working
tree 906 / 40 / 30, with identical failure names. The scroll-annotation tests
now use a forced-full twin.

**Remaining for the P2 exit.** Entrance and lifecycle frames still walk display
ancestors. Hover-change frames still capture previous styles for all 63
registered transition nodes. Every frame clones the annotation inputs (small
maps; not measured separately). Layout propagation, validation, child-surface
requests and the dashboard's P3 list path are unchanged.

## 2026-10-21 — Dashboard pass audit and P3 keyed native lists

`working tree` (baseline `1d50170a`) · area: compiler tree build, fit sizing, template patching

**Pass audit.** The dashboard's repeated visits came from nested building.
`build_widget_node`, its selective variant and `build_component_ref`
validated and normalized accessibility for each subtree they returned, so
the work was O(nodes × depth). The completed tree is now normalized once.
`resolve_fit_sizing` walked the descendants again for every fit-sized
ancestor. It now returns extents bottom-up in one visit per node; promoted
popovers and `position: fixed` subtrees are still excluded. Gates:
`compiler_normalizes_completed_tree_once` and
`nested_fit_extents_visit_once_and_respect_surface_boundaries`.

**P3 keyed native lists.** A `{#for … key={…}}` whose body contains only
native elements, text and expressions, with no handlers, two-way or instance
bindings and no nested control flow or components, records a
`KeyedTemplateList` with its source, item name, key expression and ordered
keys. When the source changes, the patcher re-evaluates it once per list. If
the keys are unique strings or numbers in the same order and the length is
unchanged, it refreshes the captured item local only on changed items' nodes,
and those nodes go through the normal property patch and frame dirty set.
Any key, order or length change, a duplicate key or an expression failure
falls back to the rebuild path.
Gates: `keyed_list_item_patches_preserve_pixels_and_structural_fallbacks`
(pixel parity against a forced rebuild across mutate/replace/reorder/append/
remove/duplicate/empty), `keyed_list_one_item_write_does_not_patch_clean_siblings`
(one patched node, no tree build, at 8 and 256 items),
`keyed_list_structural_body_and_duplicate_keys_keep_rebuild`.

**Visits** (release `glass_dashboard_spectrum_profile`, 151 nodes, per frame,
run 2 of the third invocation):

| Pass | Before → after |
| --- | --- |
| `validation` | 1,657 → 151 |
| `layout_extents` | 763 → 151 |
| `accessibility_normalize` | 567 → 0 |
| `accessibility_project` | 152 → 100 |
| `layout_build` / `layout_sync` / `layout_discovery` | 151 / 0 / 0 → 0 / 25 / 151 |
| `style_resolve` | 137 → 47 |
| `restyle_scan` | 59 → 336.5 |
| `retained_sync` | 63 → 35 |

The `tree_build` stage (1.009 ms/frame, 0.600 ms of it the Player
component) no longer appears. Layout rose from 0.165 to 0.274 ms/frame on the
sync-and-discover path, and the patched-node restyle scans about 2.2× the
tree. Both are P2 targets.

**Timing.** AMD Ryzen 7 7840HS, release (thin LTO, one codegen unit), CPU Skia
raster 1920×1080, `taskset -c 2`, 32 spectrum bars, 120 measured frames per
run. Three alternating invocations each of the saved baseline test binary and
the candidate (3 runs each; the baseline's first warm-up run of invocation 1,
8.3/3.8 ms mean, excluded):

| | mean | p50 | p90 |
| --- | --- | --- | --- |
| Before | 2.955–3.084 ms | 2.921–3.003 ms | 3.054–3.428 ms |
| After | 2.119–2.292 ms | 2.105–2.172 ms | 2.224–2.593 ms |

About 28% per frame. Both changes are in the candidate binary, so the audit's
and the keyed list's shares are not separated.

**Verified.** Release `mesh-core-shell --lib` (all tests, 8 threads): the
baseline binary and the candidate both fail the same 42 tests. Elements:
301 passed / 7 ignored. Frontend: 89 passed / 2 failed. Both failures are the
known `phase87_layout_display_source_semantics_survive_lowering` and
`shipped_settings_surface_compiles_with_local_pages`. While writing the
fallback test, two sibling keyed loops with overlapping keys under one parent
panicked on a NodeId collision. The collision predates this work, and the
loop identity has no loop discriminator. Filed in the backlog; the test gives
each loop its own parent.

## 2026-10-21 — P2 W1: patched-frame restyle was already scoped; paint-only patches keep geometry

`06d5750f` (baseline `55800ed5`) · area: patched-binding restyle and layout decision

**The workstream's premise was wrong.** At the baseline, dashboard spectrum
frames already took the path-directed `restyle_targets_by_path`. A trace of
`finalize_tree` showed scoped restyle with 23–25 patched nodes and no SCRIPT or
TEXT dirty. The 336 `restyle_scan` visits per frame are about 24 targets × a
path depth of about 14: each target re-walks its ancestors. They are not a tree
scan. The full-tree cost on these frames is elsewhere. Every patch frame
carries LAYOUT, and the dashboard's patched property (`style:height`) really
is layout. So annotation, layout sync and discovery, retained discovery,
validation and animation sampling each still visit all 151 nodes. That is W2's
work.

**Change.** `ComputedStyle::same_layout_inputs` compares two styles with
paint-only, animation-setup and inheritance-bookkeeping fields ignored. Any
field not listed counts as layout. The scoped restyle raises `layout_changed`
when a re-resolved style differs in a layout input. A patched frame drops
LAYOUT and reuses retained geometry when no patched prop was LAYOUT-class and
no layout input changed. Typed props such as `text`, content, `name` and `src`
are LAYOUT-class, so they keep the full path. Free-form `style:*` bindings are
caught by the style comparison.

**Visits.** Paint-only patch (gate fixture, 16 siblings): retained discovery
22 → 0, `restyle_scan` 4 and `style_resolve` 2, equal at 16 and 1,024
siblings. Dashboard and dock per-pass visits are unchanged (`restyle_scan`
336.4, `retained_discovery` 151, `layout_discovery` 151 on the dashboard).

**Timing.** Release (thin LTO, one codegen unit), CPU raster, `taskset -c 2`,
three alternating base/candidate invocations of three 120-frame runs each.
Agent-measured; another agent was building on other cores at the time.

| Fixture | Base mean / p50 / p90 | Candidate mean / p50 / p90 |
| --- | --- | --- |
| `glass_dashboard_spectrum_profile` | 2.31–2.60 / 2.31–2.57 / 2.47–2.83 ms | 2.36–2.57 / 2.35–2.56 / 2.51–2.80 ms |
| `glass_dock_hover_animation_profile` run 0 | 3.72–3.85 / 2.89–3.09 / 3.21–3.29 ms | 3.67–3.78 / 2.92–2.96 / 3.21–3.40 ms |

No change within noise. None was expected for these fixtures; the win is for
bound paint-only properties (colour, background, opacity).

**Verified.** New gate `patched_frame_restyle_visits_scale_with_the_patch_not_the_tree`
(in `tools/check-performance`). It patches a keyed item's `style:background`
and an inherited `style:color` on a container, checking that descendant text
changes. Visits are equal at 16 and 1,024 siblings, retained discovery is 0, a
full retained diff finds nothing, and a forced-full twin has identical pixels
and computed styles. Release `mesh-core-shell --lib`: 42 failures before and
after, with identical names. Elements: `style_profile_matrix_matches_supported_css_properties`
fails both with and without the change. Not attempted: walking sorted targets
with a shared prefix, which would cut `restyle_scan` 336 → about the union of
the paths. It is negligible in time.

## 2026-10-21 — P4 W6: pipelined GPU presentation and render-path diagnostic

On main after `f121a52e` (agent baseline `55800ed5`) · area: presentation, scene worker, shell present seam

**Change.** `present_with_damage` no longer waits for the scene worker. A scene
canvas is submitted and returns `PresentStatus::Submitted`. The worker signals
an eventfd after publishing, `wait_for_events` polls it (`WaitReason::SceneComplete`),
and the backend imports, attaches and commits on that wake. Frames commit in
submission order, and a popup never commits before a still-pending parent. A
frame commits only if the worker still holds it as current and the compositor
object is the one it was painted for. A frame older than 2 s disables GPU
presentation. While a frame is in flight the surface is gated by the existing
buffer-release wait, so other surfaces and the next frame's script and layout
run. Hiding a surface cancels its frame. The shell treats `Submitted` as
presented. A completion that did not present (superseded, resized away,
buffers busy, GPU error) forces a full repaint of its target. The fence,
release-lease and SHM fallback rules are unchanged. `GpuPresenter` logs one
`render path: GPU (…)` / `CPU/SHM (reason)` line and exposes
`PresentationEngine::render_path()`. GPU was already the CLI default.

**Timing.** Agent-measured. Live Hyprland at 120 Hz, AMD 780M as the
compositor main device, release (thin LTO, one codegen unit), `taskset -c 10`.
The new ignored `scene_pipelining_profile` alternates serialized (old wait) and
overlapped modes in one binary. Each frame paints 160 blurred rounded rects at
full surface plus synthetic next-frame CPU work. Three invocations (two with
4 ms of work, one with 1 ms), 6 rounds × 120 frames each.

| Metric | Serialized | Overlapped |
| --- | --- | --- |
| Frame N+1 work start after frame N submit, p50 (4 ms work) | 1.02–1.64 ms | 0.00 ms |
| Same, p90 (4 ms work) | 1.45–2.12 ms | 0.00 ms |
| Same, p50 (1 ms work) | 1.67–2.32 ms | 0.00 ms |
| Frame interval p50 | 8.33–8.43 ms | 8.32–8.37 ms |
| Frame interval p90 | 8.57–8.95 ms | 8.56–8.87 ms |

The UI thread gets back the whole GPU wait (1–2 ms per GPU frame). The frame
interval does not change because this load is bound by 120 Hz frame callbacks.
An unpinned run on a busier system (not vsync-bound, about 13 ms intervals)
showed 10.8–13.1 vs 12.7–13.8 ms p50; it was not repeated under controlled
conditions. No shell-level end-to-end measurement exists: shell tests build
without the `gpu` feature. `gpu_frame_cost_workload` is unchanged (render
crate untouched). For reference, the 780M full surface is 1.97–2.04 ms against
35.0–36.4 ms for CPU raster plus SHM copy.

**Verified.** New live tests `scene_frame_in_flight_survives_hide_resize_and_destroy`,
plus `scene_worker_exports_and_presents_frames_on_a_live_compositor` updated for
`Submitted` and retrying on busy buffers. Both pass on the live session; re-run on main: presentation release with `gpu` 112 passed, live matrix 5 passed / 1 ignored.
Agent-run release suites through `nix develop -c`, against a clean
`git archive 55800ed5` baseline: render 332 passed / 18 ignored and presentation
lib 112 passed on both sides, with identical names. Shell lib baseline has 43
failures and the candidate 42; the difference is the flaky
`resource_preparation_job_cancels_and_polls_without_blocking_the_caller`, and the
candidate has no new name. Scene preparation narrowed by retained revision
(W6 part a) is deferred until after W3.

## 2026-10-21 — P0 W4: live glass replay gate; the live dock never idles

On main after `d50b6c41` (agent baseline `55800ed5`) · area: profiling, live replay

**Change.** `live_glass_replay` (ignored, release only) runs the real `Shell`
event loop against the compositor in `WAYLAND_DISPLAY` under the `glass`
profile. It copies `config/` into a temp sandbox with private settings, module
graph, IPC socket, `MESH_HOME` and `XDG_STATE_HOME`, injects fixed service
payloads, and starts no host backends. It drives synthetic input through
`pending_wayland_events` and replays:
1. bar clock ticks for 8 s;
2. a dock hover sweep of 120 moves across the 10 pinned tiles;
3. dashboard open plus 120 spectrum updates at 33 ms;
4. Settings open and an Appearance two-finger scroll.

A test-only capture buffer records every `TotalSurfaceRender`/`PresentCommit`
sample and each frame's `node_visits`. The production seams (the
`replay_hooks` driver call, sleep clamp and backend suppression) exist only under
`#[cfg(test)]`. `tools/check-performance --live` runs it `MESH_LIVE_RUNS`
times (default 3), pinned to `MESH_LIVE_CPU`. With no compositor the test
skips and passes. Its structural assertion requires every live dock hover frame
to stay within the per-pass maxima of its frame class in the CPU fixture
`glass_dock_hover_animation_profile`. That assertion **fails today**, which is
the finding below. Layer namespaces are not unique, so stop a desktop shell
before running it.

**Live results.** Agent-measured, three runs, CPU raster (the GPU build also
reported CPU; not investigated, and the agent's tree predates W6's render-path
diagnostic), `taskset -c 6`, live Hyprland 120 Hz.

| Workload / surface | Frames | Mean | p50 | p90 |
| --- | --- | --- | --- | --- |
| Clock tick, `glass-bar` | 8 | 5.6–7.7 ms | 6.0–6.1 ms | 7.8–8.0 ms |
| Clock window, dock (no input) | 430–439 | 16.7–17.0 ms | 16.5–16.8 ms | 17.8–18.2 ms |
| Dock hover sweep, dock | 120 | 39.7–40.2 ms | 38.9–39.4 ms | 45.6–46.9 ms |
| Dashboard spectrum, dashboard | 119 | 100.9–103.1 ms | 99.4–101.6 ms | 103.3–107.2 ms |
| Settings Appearance scroll | 53–64 | 22.9–30.5 ms | 19.9–31.6 ms | 33.0–34.4 ms |

First present after an open request: dashboard 63.6–72.1 ms, Settings 85–92 ms.
The dashboard figure is suspect. During the spectrum window every surface
reports about 100 ms (dock 102, widgets 101, bar 99), so `total_surface_render`
probably includes cross-surface serial work. Check that attribution before
optimizing from it.

Orchestrator spot-check on main (W1 and W6 included), one run, `taskset -c 2`,
CPU raster. The clock window's dock painted 296 frames in 8 s with no input:
21.2 ms mean, 37.0 ms p90, `retained_discovery` 1,623, annotation 229 and
`restyle_scan` 117 visits per frame. Dashboard open first present 75.8 ms,
Settings 101.8 ms.

**Finding.**
- **Idle dock.** The live glass dock repaints continuously at about 37–54 fps
  with no input, rediscovering most of its 1,877-node tree each frame. The CPU
  fixture's `wants_render` gate never shows this.
- **Live hover.** 80–100 of 119 live hover frames walk the whole tree, outside
  the fixture's HoverChange and AnimationOnly classes: annotation 1,877, restyle
  about 1,876, validation 3,754–11,262, `accessibility_normalize` up to 3,754,
  `display_ancestors` about 1,840. The scoped interaction path of P2 step 1 is not
  reached on a live surface.

**Verified.** Agent release `mesh-core-shell --lib`: 43 failures at baseline and
42 after, with no new name. The difference is the flaky
`signal_requests_ordinary_shutdown_and_wakes_the_loop`, which passed. Tried and
reverted: a symlinked modules dir (fails profile resolution), an IPC socket at
the sandbox root (refused as unsafe), a single apps injection before the dock's
first paint (the list stayed empty; a later `available:false` then the full
payload populated it, cause unknown).

## 2026-10-21 — P0 live: the idle dock repaint loop and live hover rebuilds

On main after `634af104` · area: resources, template patching, live replay

**Idle dock.** `resolve_icon_for_render` (production path, not `cfg(test)`)
cached no negative result. A missing icon queued a resolution job on every
paint. The job also found nothing, notified the component's
`ResourcePaintConsumer`, and the shell's `request_paint` cleared the child
display lists and invalidated the pixels: a full repaint that queued the job
again. The glass dock's fallback `application-x-executable` (size 64) is
missing, so one 8 s idle window queued 5,939 jobs. The CPU fixture never shows
this because its paints run outside a consumer scope. Fix: a job that settles
`Missing` is remembered per resource revision and wakes no consumer. Test:
`production_icon::missing_icon_resolution_does_not_request_repaints` fails
before the fix.

**Live hover.** Every tile crossing fully rebuilt the 1,877-node template, for
three reasons:
1. `onpointerenter` runs inside `handle_component_input`, which holds
   `last_tree` outside the component. The handler's effect rewrote `apps`, and
   `try_patch_template_writes` refused with no tree, so the frame took
   `SCRIPT_NARROW`. Writes made while a dispatch holds the tree (input, child
   surface input, due disclosures, long presses, element actions) now patch
   when the tree returns. Nested dispatches defer to the outer one.
2. `patchable_keyed_loop` rejected any loop body with an `on*` attribute, so
   `apps` stayed unpatchable. Handler expressions that capture loop locals are
   now recorded in `TemplateBindings` and re-bound to the patched item's
   locals. A stale binding would act on the old item.
3. The CPU fixture never measured this. Its tile bounds came from the first
   paint, mid `dock-in` entrance, so every move after the first hit the slot
   below the button and `onHover` ran once per process. The fixture now takes
   the bounds after the entrance settles, starts each run from outside the dock
   and paints at 16 ms pacing, in both `glass_dock_hover_animation_profile` and
   the replay's envelope copy.

Test: `keyed_list_handler_write_during_input_patches_and_rebinds_item_handlers`.
Without the deferral it fails on the patch assertion; without the re-bind it
clicks with the stale item (`"b"`, not `"b*"`).

**Live results.** `MESH_LIVE_CPU=2 nix develop -c ./tools/check-performance
--live`, release, CPU raster, live Hyprland 120 Hz, 3 runs. Before figures are
the W4 entry's agent runs.

| Measure | Before | After |
| --- | --- | --- |
| Dock frames in the 8 s idle window | 430–439 (spot check 296; 406 this session) | 0, 0, 0 |
| Dock hover mean | 39.7–40.2 ms | 24.8–25.9 ms |
| Dock hover p50 | 38.9–39.4 ms | 21.9–22.8 ms |
| Dock hover p90 | 45.6–46.9 ms | 33.8–37.4 ms |
| Hover frames on the full path | 80–100 of 119 | 0 (20 hover change, 99 animation only) |
| `live_dock_visit_outliers` | fails | 0, 0, 0 (gate passes) |

The dashboard spectrum mean also read 85.8–92.9 ms (was 100.9–103.1). That is
consistent with the dock no longer burning CPU beside it, but cross-surface
attribution is still unchecked (backlog), so this is not claimed as a win. Of
nine runs with all the fixes (six during the investigation, three in the gate),
one showed 19 dock frames in the idle window (restyle-scan frames, about 30 ms
each) and eight showed none.
The likely cause is boot settling spilling into the window; this is
unconfirmed.

**CPU fixture.** `glass_dock_hover_animation_profile`, release, settled tiles,
unpaced, steady runs 1–2. The fixture's shape changed in this entry, so these
figures are not comparable with earlier entries. Before the handler fixes: mean
7.1–7.4 ms, p90 26.0–28.1 ms; tile-change frames annotated, laid out and
validated the whole tree (1,877 / 1,877 / 11,262). After: mean 4.7–5.1 ms, p90
15.3–15.5 ms, annotation 13 per frame, no layout build or validation. Patched
hover frames still resolve style for about 1,880 nodes (backlog).

**Tried and reverted.** Re-evaluating `EventHandlerCall` arguments: the parser
never produces that variant (handlers are `EventHandlerExpression`). Pacing the
fixture alone: live frames still exceeded the fixture's `display_build` (61 vs
37). Those frames are the dock row's own `:hover` transition at sweep entry,
which the fixture reaches only by entering from outside.

**Verified.** Release suites against a `git worktree` of `634af104`: shell lib
917/42 vs 916/42 baseline, with the same 42 failure names (the extra pass is
the new test). Frontend 89/2 and elements 301/1 have identical failure names
on both sides. Render 334 passed, 0 failed.


## 2026-10-21 — surface render totals exclude work on other surfaces

After `8fe3781a` · area: profiling attribution

**Finding.** Parallel CPU raster split parent rendering into preparation,
shared raster replay and presentation, but `total_surface_render` kept an
`Instant` from the start of preparation until presentation finished. Every
surface therefore included later surfaces' preparation, the entire raster
batch wait and earlier surfaces' presentations. Child popups inherited the
parent's start time, including work for unrelated parents and sibling popups.
This confirms the attribution defect suspected in the W4 dashboard results;
those live totals cannot be treated as per-surface work costs.

**Change.** Parent totals sum their own preparation duration, their individual
CPU replay duration (already measured by the raster worker), and their own
presentation tail. Child timers start at child subtree painting. Shared raster
queueing/wait time is excluded, as are asynchronous GPU execution and compositor
display latency. The profiling guide defines these boundaries. Allocation
counters retain their existing scope; this change only corrects timing.

**Validation.** The two-surface regression uses CPU canvases at 64×24 and
injects 100 ms into each paint of the second surface. It requires that surface
to retain its own delay while the first surface reports less than half its
cost, and checks that total timing includes CPU paint. Corrected live glass
numbers still require a replay; no runtime speedup is claimed.

Debug serial validation: render tests 9 passed; child-surface tests 25 passed;
profiling tests 14 passed / 1 failed. The failure is the previously recorded
`profiling_snapshot_groups_backend_stage_proof_under_expected_provider_identity`
(missing `PollUpdate`; see the 2026-10-21 dashboard pass audit entry). No live
replay was run for this change.


## 2026-10-21 — live dock gap is CPU raster; explicit GPU replay works

After `e04e6cb9` · area: live measurement, render-path diagnostics

**Reporting.** The live replay now prints non-attribution stage means per
rendered frame, separate deferred CPU replay and recording/immediate paint
means, and `PresentationEngine::render_path()` including fallback reasons.
`tools/check-performance --live` accepts `MESH_LIVE_FEATURES`; its default
remains CPU-only, while `MESH_LIVE_FEATURES=gpu` matches the CLI's default
feature. No renderer optimization or routing change was made.

**Measured.** Release (`opt-level=3`, thin LTO), `--features gpu`, same test
binary, Hyprland 120 Hz on 2880×1800 at scale 1, process pinned to CPU 2.
Three fresh processes per mode, interleaved CPU/GPU after compilation ended;
CPU uses `MESH_RENDER_GPU=0`, GPU uses `MESH_RENDER_GPU=1`. Each process runs
the full replay: 8 s clock window, 20 tile crossings with 6 synthetic moves per
tile, dashboard open/120 spectrum updates, and Settings Appearance scrolling.
The dock has ten pinned apps plus 150 installed entries. Compositor layer
snapshots in all six runs show a **2880×114 live dock**, whereas the CPU visit
fixture paints **2880×180**. The dock produces 119–120 CPU frames and 203–214
GPU frames over the hover window; these are per-rendered-frame work comparisons,
not identical frame sequences or end-to-end latency comparisons.

Ranges of per-run dock means, milliseconds:

| Work | Forced CPU | GPU enabled |
| --- | --- | --- |
| Preparation excluding paint and presentation (total − paint − present) | 5.152–5.673 | 5.000–5.444 |
| Recording/immediate paint | 0.428–0.472 | 0.525–0.636 |
| Deferred CPU raster replay | 19.330–20.643 | none; raster runs asynchronously on GPU |
| Presentation call/submission | 0.108–0.135 | 0.487–0.650 |
| Total attributed synchronous work | 25.045–26.924 | 6.012–6.668 |
| Per-run p90 of total work | 34.009–36.664 | 7.437–10.297 |

The raster replay accounts for about 77% of the CPU total. Presentation does not
explain the gap. GPU diagnostic: `GPU (device 0xe281, format 0x34324241,
modifier 0xffffffffffffff)`; sysfs identifies the compositor device as AMD
`1002:15bf` at `/dev/dri/renderD129`. Forced-CPU diagnostic explicitly says
`CPU/SHM (MESH_RENDER_GPU=0)`. Current GPU replay initializes successfully;
the default replay command previously omitted the GPU feature. This does not
reconstruct every historical invocation described as a GPU build.

**Fixture limits.** The visit fixture executes before `Shell::new()` initializes
the wallpaper backdrop and uses a default paint context with zero output size.
`draw_refraction` skips missing backdrop sources or zero output dimensions.
The fixture also rasterizes directly while the measured live CPU frames replay
recorded paint. Similar node counts therefore do not establish equal raster
workloads. The relative contributions of backdrop content versus replay mode
were not isolated here; a timing fixture with live raster parity is in the
backlog. Do not compare the older ~5 ms fixture number as though it paints the
same pixels as the live shell.

**Corrected dashboard attribution.** Its spectrum window now charges the
dashboard 86.084–87.445 ms in CPU mode versus 4.592–5.305 ms synchronous work
in GPU mode. In CPU run 1 the bar reads 4.499 ms and widgets 11.235 ms, rather
than all inheriting ~100 ms. GPU worker execution, queued waits and compositor
display latency are excluded. Existing GPU `first_present` also marks accepted
submission, not actual compositor commit; that measurement issue remains open.

**Gates.** Final CPU replays pass 3/3 with zero visit outliers. Final GPU replays
fail 3/3 with 15, 7 and 16 outlier frames. The sampled differences include seven
animated nodes against the CPU envelope's six (`animation_lookup` 50 versus
42), accessibility projection 30 versus 26, and retained lookup/sync 45/15
versus 38/13; hover-change projection also differs. No full-tree rebuilds are
reported. Faster GPU pacing and overlapping animations are a likely reason,
but that is not yet a proven complete explanation. The envelope was not
relaxed or bypassed in the checked-in tool. GPU timings were emitted before
the assertion failed and are retained as measurements, not passing gate proof.

Raw final logs, compositor geometry snapshots and `summary.json` are under
ignored `profiles/live-attribution/` (`final-cpu-{1,2,3}.log` and
`final-gpu-{1,2,3}.log`). Earlier exploratory captures are separate. Reproduce a
single fresh process with `MESH_LIVE_FEATURES=gpu MESH_LIVE_CPU=2
MESH_LIVE_RUNS=1 nix develop -c ./tools/check-performance --live`, setting
`MESH_RENDER_GPU=0` or `1`; repeat three times per mode. The GPU assertion
currently returns a failure, as recorded above. `bash -n tools/check-performance`
and `git diff --check` pass. All replay processes exited and removed their
private state; no desktop shell was stopped.

**Decision.** There is no demonstrated GPU routing defect in the current
production path. CPU raster explains most of the live/fixture gap; further
pipeline work addresses the remaining ~5 ms of preparation rather than that
~20 ms raster cost. Restore measurement parity for the GPU structural gate and
CPU raster fixture; W2/W5 remain the next planned pipeline work.

## 2026-10-22 — P2 W2: layout-class patch frames lay out the patched branch

On main after `f49ef59b` · area: layout, template patching

**Change.** `LayoutEngine::compute_incremental_for_stable_tree` lays out a
structurally unchanged tree from an explicit dirty set. Every full pass seeds a
per-node projection (`layout/sparse.rs`): the Taffy rect, fit extents and
visibility. A stable-tree pass syncs only the dirty nodes into Taffy, rewrites
their ancestor branches, and skips any subtree whose projected rect and
visibility are unchanged. Siblings the patch moved are still checked. It
reports the nodes whose final geometry changed in
`PerSurfaceLayoutState::changed_nodes`. In the shell, `finalize_tree` takes this
path on patch frames whose restyle was path-scoped, with the dirty set made of
the restyled nodes, the patched nodes and the surface root. Whole-tree
`layout_dirty_node_snapshots` discovery and `validate_widget_tree` are skipped
there. Other frames keep the old path. Gate:
`patched_frame_layout_visits_scale_with_the_patch` (visits equal at 16 and
1,024 clean siblings; rects and pixels equal a forced-full twin). The elements
test `stable_tree_layout_matches_full_layout_and_reports_moved_siblings`
compares against a full layout in six modes.

**Bugs found by existing tests during installation.**
- The subtree skip ignored `hidden_ancestor`. A closed sheet inside a dialog
  that had just opened kept a stale "hidden ancestor" entry, so opening the
  sheet hit the stays-hidden early return and laid it out 0×0
  (`nested_modal_escape_closes_only_sheet_and_returns_to_its_opener`).
- The shell writes the surface root's width and height just before layout,
  outside the restyle, so Taffy kept the stale root style. A navigation-bar
  audio patch then laid the bar out against 80 px instead of its 40 px content
  (`phase98_pixel_equivalence_backend_update`). The root now always joins the
  dirty set.

**Measurements.** `glass_dashboard_spectrum_profile`, release, 120 spectrum
updates, three runs each.

| Per frame | `f49ef59b` | After |
| --- | --- | --- |
| `layout_discovery` | 151 | 0 |
| `validation` | 151 | 0 |
| `layout_write` | 154 | 43 |
| `layout_extents` / `layout_fit` | 151 / 151 | 32 / 32 |
| `layout_sync` | 25 | 193 |
| Mean | 2.21–2.41 ms | 2.02–2.22 ms |
| p50 | 2.16–2.27 ms | 1.98–2.18 ms |

The timing gain is small and the ranges nearly overlap; the structural change
is the result. `layout_sync` grows because each dirty node's path is resolved
from the root (backlog). Still unchanged per frame: annotation 151, retained
discovery 151, animation previous-style and sample 151, restyle scan 336. The
dashboard tree is 151 nodes. `tools/check-performance --workloads-only` passes
every gate.

**Verified.** Release suites against a worktree of `f49ef59b`: shell lib
919/42 vs 918/42 with identical failure names (the new gate is the extra
pass). Elements 302/1 and frontend 89/2 have identical failure names on both
sides. Mutation check: with the stable-tree call disabled, the gate fails on
`layout_discovery` 25.

## 2026-10-22 — P3 W5: typed binding targets and retained binding addresses

`working tree` (baseline `4d6b37bb` plus the pre-existing working-tree changes,
compiled and saved before editing) · area: compiler bindings, template patches,
key dependency metadata

Element bindings now retain their resolved `Prop` or explicit free-form
`AttrKey` at build time. Patches compare resolved values without allocating a
scratch attribute map or resolving names again, then use the typed setter's
`ChangeClass`. Scalar and structured values keep their original runtime types;
equal legacy text representations retain the existing no-op semantics.
`class:*` and `style:*` continue to use the parser's ordinary combined class
and style bindings; computed style differences determine layout effects.

A rebuild-time index retains expression-to-target paths and per-list item
paths/snapshots. Write-time patches select these addresses directly instead of
walking the widget tree. Item snapshots publish only after all expressions
succeed, alongside the patched tree. Plain name/dotted key dependencies come
from the existing full_moon expression AST: unchanged item-field inputs reuse
the previous validated key. Changed inputs and complex/dynamic keys still
execute through Luau; key/order/length changes and duplicates retain the rebuild
fallback. This is dependency analysis, not another expression evaluator.
Collection snapshots still require item comparisons; write-time item deltas
remain open under P3/D4.

**Structural gates.** `binding_patch_visits_no_target_discovery` counts the
handler/patch dispatch itself, before paint: one patched node, zero target
discovery visits and zero runtime key validations at both 16 and 1,024 keyed
siblings, across repeated item and inherited-color writes. Every frame matches
a forced-rebuild twin's pixels/computed styles, and the full retained diff finds
no omitted changes. `typed_binding_setters_preserve_values_and_change_classes`
covers numeric, boolean, semantic and free-form structured bindings.
`keyed_list_dynamic_keys_and_nested_key_changes_keep_rebuild_parity` covers
nested, dynamic-index and function keys across data/key/duplicate changes.
The existing keyed-list, service-binding and scoped-restyle/layout gates pass.
The source-offset sibling-loop discriminator and its regression already existed
in the starting working tree; retained and verified them, and added the
collision regression plus the new binding gates to `tools/check-performance`.

**Measured.** AMD Ryzen 7 7840HS, `nix develop`, release (thin LTO, one codegen
unit), CPU Skia, `taskset -c 2`, `glass_dashboard_spectrum_profile`: 151 nodes,
32 spectrum bars, 1920×1080, 30 warm-up frames then three 120-frame samples per
invocation. Three alternating baseline/candidate invocations (nine samples per
side), after all compilation and other tests finished:

| | mean | p50 | p90 |
| --- | --- | --- | --- |
| Before | 2.035–2.286 ms | 2.008–2.236 ms | 2.164–2.694 ms |
| After | 1.958–2.136 ms | 1.916–1.998 ms | 2.167–2.700 ms |

Median sample p50 is 2.029 → 1.960 ms (about 3.4%). Mean and p90 ranges overlap;
this is a modest p50 improvement, not evidence of a large frame-time win. The
structural exit gate passes. Stop W5 here; downstream full-tree passes belong
to W3/W7, rather than extending this change with further local scoping.

**Verified.** Full release shell suite, eight threads: 922 → 925 passed,
44 failed and 31 ignored on both saved binaries; the 44 failure names are
identical. Elements: 306 passed / 7 ignored. Expressions: 8 passed / 1 ignored.
Frontend: 89 passed and the two already recorded failures,
`phase87_layout_display_source_semantics_survive_lowering` and
`shipped_settings_surface_compiles_with_local_pages`. Shell syntax check passes
for `tools/check-performance`. The shared pipeline design note stays pending
for W3/W6/W7; all pending notes remain linked from the backlog.


## 2026-10-22 — W7: retained discovery retired from stable frames

`working tree` (baseline: saved release binary at task entry, `4d6b37bb` plus
pre-existing changes including W5) · area: retained synchronization, layout
change reporting, annotation and animation writes

**Change.** Stable frames synchronize producer-reported nodes and subtrees
through immutable snapshot paths. The former full-tree retained discovery and
layout-candidate discovery helpers are compiled only in tests. Full layout
passes report changed geometry while updating their existing projection;
paint-only layout clears the report. Scoped layout, restyle, semantic
normalization, scroll annotation, and animation reports select retained updates.
Selected topology is checked before any retained snapshot is mutated; stale
paths, changed child lists, and rebuilt trees use full reconciliation.
Overlapping subtree/node selections synchronize each node once.

**Completeness.** `MESH_VERIFY_RETAINED=1` runs a test-only full verifier after
every paint, outside visit counters. It checks retained categories, node-owned
render categories, and stale snapshots. It uses the renderer's authoritative
render diff: the renderer-global resource generation can advance during
parallel tests and is invalidated separately. A deliberate omitted-layout
mutation proves the verifier fails. The verifier exposed scroll-metadata writes
missing from annotation reports, semantic/scroll changes missing from narrow
rebuild comparison, and raw border-radius clamping missing from animation
reports because effective samples were equal; those producers now report them.

**Structural gates.** `patched_frame_layout_visits_scale_with_the_patch` now
requires zero retained discovery and constant retained synchronization at 16 and
1,024 clean siblings, plus full retained completeness and forced-full pixel and
layout parity. `retained_change_paths_cover_geometry_and_overlapping_subtrees`
covers moved siblings, overlapping scopes and topology recovery. Added a raw
radius-clamping regression and updated the full-frame animation twin to use its
explicit forced-full switch. Lifecycle coverage checks the reported subtree
before the normal post-entrance snapshot retirement. The relevant structural
gates in `tools/check-performance` enable the full verifier.

**Measured.** AMD Ryzen 7 7840HS, `nix develop`, release (thin LTO, one codegen
unit), CPU Skia, `taskset -c 2`, `glass_dashboard_spectrum_profile`: 151 nodes,
32 spectrum bars, 1920×1080, 30 warm-up frames, three 120-frame samples per
invocation. Three alternating baseline/candidate invocations give nine samples
per side. Candidate also includes concurrent W3 changes. A concurrent W3 build
was active; these establish structural counts, not an isolated latency win.
Raw logs and saved binaries are under `/tmp/mesh-w7/`.

| Per frame, range across nine samples | Before | After |
| --- | --- | --- |
| `retained_discovery` | 151–151 | 0–0 |
| `retained_sync` | 35–35 | 35–35 |
| `retained_lookup` | 0–0 | 209–209 |
| `layout_discovery` | 0–0 | 0–0 |
| Render-object synchronization | 0.066–0.078 ms | 0.062–0.075 ms |
| Total mean | 2.360–2.949 ms | 2.209–2.921 ms |
| Total p50 | 2.312–2.911 ms | 2.132–2.768 ms |
| Total p90 | 2.821–3.476 ms | 2.648–4.080 ms |

Timing ranges overlap; no latency speedup is claimed. Stop W7 at its structural
exit gate. Repeated root-to-node lookup steps remain explicit work; sharing
path prefixes is recorded in the existing backlog item.

**Verified.** Saved release baseline: 925 passed / 44 failed / 31 ignored.
Release production candidate: 933 passed / 42 failed / 31 ignored, with no
added failure names; the two scoped-scroll tests now pass. Full debug suite
with the corrected verifier: 935 passed / 40 failed / 31 ignored; no added
failure names, omitted changes or stale snapshots. The early strict verifier
reported a parallel global-resource-generation change; switching to the
existing render-category diff corrects that test-only mismatch. Release
elements: 309 passed / 7 ignored. Production `cargo check -p mesh-core-shell`
passes. Changed Rust files were formatted; shell syntax and whitespace checks
pass. The shared pipeline note remains pending for the remaining W3/W6 work;
all pending design notes remain linked from the backlog.

**Additional workload checks.** The saved release candidate also passes
`navigation_hover_profile` and `glass_dock_hover_animation_profile`; these
are workload validation, not isolated latency claims.

### 2026-10-22 — W3: scope remaining frame consumers

**Implemented.** Display ancestor discovery follows checked retained paths, with
full discovery only for invalid paths. Transition previous values come directly
from immutable snapshot records; sampling selects restyled and registered
animation nodes. Lifecycle classes retain their base values, restore without
overwriting intervening binding writes, and invalidate scoped interaction
restyles instead of rebuilding the tree. Stable layout and semantic reindexing
reuse structural validation; public/full entry points still validate, and
structural changes retain the validated fallback.

Child-surface requests retain candidate paths, reference indexes and reverse
dependencies. Dirty paths refresh affected requests, including trigger geometry,
overflow, content extents and lifecycle changes. Closed popovers retain only
self/ancestor dependencies until opened. Cached requests and diagnostics match
the full collector, including request ordering. Request work is now counted in
the paint counters; the old paint counter's zero excluded collection and is not
a valid before/after comparison.

**Structural gates.** `display_ancestors_visit_only_retained_paths`,
`transition_and_lifecycle_frames_visit_only_changed_nodes`,
`retained_layout_validates_only_structure_changes`,
`semantic_reindex_reuses_validated_structure`,
`child_surface_requests_visit_only_dirty_dependencies`, and
`closed_child_surface_requests_skip_clean_descendants` compare 16 and 1,024
clean siblings/descendants. They cover constant scoped visits, zero retained
validation, semantic and request parity, invalid-structure/path fallbacks,
actual child lifecycle setters and marker removal. Transition/lifecycle twins
also compare pixels/styles with full frames. Shell gates run with
`MESH_VERIFY_RETAINED=1`; lifecycle restoration has a separate binding-write
regression. Gates are wired into `tools/check-performance`.

**Measured.** AMD Ryzen 7 7840HS, `nix develop`, release (thin LTO, one codegen
unit), CPU Skia (`MESH_RENDER_GPU=0`), `taskset -c 2`, verifier disabled during
timing. Saved baseline is `4d6b37bb` plus the starting workspace's W5 changes;
the candidate includes concurrent W7 work. These are combined workspace
measurements, not an isolated W3 latency attribution. Three alternating
baseline/candidate invocations per workload; no compile ran during final timing.
Raw logs, script and saved binaries are under `/tmp/mesh-w3/`.

Dock gate `glass_dock_hover_animation_profile`: 150 installed apps, 1,877 nodes,
2,880×180; each invocation has three 60-frame samples at 16 ms spacing (nine
samples per side). Navigation gate `navigation_hover_profile`: 1,920px width,
CSS-measured height, 25 cycles × four triggers, 100 popover opens, 400 steps and
400 painted frames per invocation (three samples per side).

| Metric, range across samples | Before | After |
| --- | --- | --- |
| Dock previous-style and animation-sample visits/frame | 14.7–14.8 | 6.2–6.3 |
| Dock display-ancestor visits/frame | 1,823.8–1,823.8 | 21.5–22.1 |
| Dock structural-validation visits/frame | 0–0 | 0–0 |
| Dock child-request visits/frame | Not counted in paint | 44.1–45.4 |
| Dock total mean | 6.049–7.968 ms | 5.650–8.184 ms |
| Dock total p50 | 4.052–6.087 ms | 3.859–6.048 ms |
| Dock total p90 | 15.131–18.148 ms | 14.714–18.010 ms |
| Navigation step mean | 0.9544–1.0008 ms | 0.6469–0.7228 ms |
| Navigation step p50 | 0.9427–0.9831 ms | 0.6328–0.6851 ms |
| Navigation step p90 | 1.1327–1.2906 ms | 0.7338–0.8869 ms |

Dock timing ranges overlap; no dock latency win is claimed. Navigation improves
in the combined candidate. Stop this wave at its structural exit gates; remaining
layout annotation, shared path prefixes and scene preparation stay in the backlog.

**Measured correction.** The first child-request cache registered descendant
extent dependencies even for closed popovers. It measured 317.7–348.1 dock
child-request visits/frame in the same release fixture. The closed-descendant
gate exposed that residual walk; pruning inactive dependencies gives
44.1–45.4 visits/frame above. Earlier measurements are retained under
`/tmp/mesh-w3/pre-pruning/`; they are not the final timing baseline.

**Verified.** Final release shell: 934 passed / 42 failed / 31 ignored versus
saved starting workspace 925 passed / 44 failed / 31 ignored; no new failure
names. The two scoped-scroll tests now pass in the combined W3/W7 candidate.
All new shell structural gates and existing visit gates pass with the full
retained verifier. Full release elements: 309 passed / 7 ignored; renderer:
323 passed / 12 ignored; interaction: 50 passed; animation: 46 passed. Rust
formatting, shell syntax and whitespace checks pass. Architecture/profiling
references and status are updated; the shared design remains linked for W6.

### 2026-10-22 — W6: retain node recordings during complete GPU scene preparation

**Implemented.** Each `SceneCanvas` retains prepared node drawings by immutable
`Arc<DisplayPaintNode>` identity, scale, effective clip and fallback module.
Clean ancestors retain their payload when only descendant topology changes and
inherited transforms/clips still agree. The cache admits at most 4,096 nodes /
16 MiB of picture storage and uniquely counted raster images (four bytes/pixel),
evicting oldest entries. Scene snapshots remain complete, immutable and usable
after skipped submissions, cache eviction, resource replacement or canvas drop.

Layer scopes, backdrop blur/refraction, scroll commands and scroll-content nodes
stay live; tooltips remain outside the node cache. No damage-clipped node picture
is reused for a different clip. Resource revision, async result publication,
font database/alias changes and newly snapshotted asset pages invalidate cached
recordings. Pending jobs prevent admission so placeholders cannot mask final
assets. The existing worker/presentation ownership and full-replay fallback
are unchanged.

**Recording seam.** Skia can inline small pictures during `drawPicture`, so
pictures alone do not establish retained command reuse. Node recordings use
recorded drawables; scene finalization freezes their immutable records. The
structural gate checks one actual scene operation per node reference as well
as preparation counters. Source checks against Skia m148:
[`SkCanvas::drawPicture`](https://github.com/google/skia/blob/chrome/m148/src/core/SkCanvas.cpp#L2634),
[`SkRecordedDrawable::onMakePictureSnapshot`](https://github.com/google/skia/blob/chrome/m148/src/core/SkRecordedDrawable.cpp#L41).
Complete-scene composition still visits references; GPU replay and live effects
are not made change-proportional by this cache.

**Gates.** `scene_preparation_records_only_changed_nodes` compares 16 and 1,024
clean siblings at scale 1.25: a clean frame records zero node operations; each
single material change records one node with at most eight operations, reusing
all other nodes. It compares bytes with uncached complete scenes and direct CPU
paint, and keeps the first snapshot unchanged across subsequent edits.
`scene_cache_preserves_effects_scroll_and_tooltip_inputs` covers affine/overflow
clips, opacity/blending, blur/backdrop, scroll offsets and tooltip opacity.
External-input and cache-budget gates cover scale/module/clip changes, result
publication, image deduplication, eviction and in-flight result rejection.
`publishing_asset_pages_invalidates_standalone_scene_recordings` checks the
standalone-to-page handoff. CPU structural gates are in `tools/check-performance`.
Hardware gates remain `gpu_workload_visual_match_gate` and
`gpu_workload_frame_cost_gate` through `tools/check-gpu-performance`.

**Measured.** Baseline `fa4e1bbb`, clean workspace before W6. AMD Ryzen 7 7840HS,
`nix develop`, release (thin LTO, one codegen unit), `taskset -c 2`. Three
alternating baseline/candidate GPU invocations; each workload has four warmups,
three samples × 20 completed frames (nine means per side). Hardware: NVIDIA
RTX 4060 Laptop and AMD Radeon 780M. Workload gate is 920×900 logical at scale 2
(1,840×1,800 device): full Settings, frosted panel 840×260, widget 138×76,
40 text lines/full, one text line 880×20, and 256 image/icon instances using
128 generated 32×32 PNG sources plus eight text rows. Measurements include UI
preparation, handoff, worker replay, dmabuf copy/fence and GPU completion, not
compositor import/scanout. No build ran during these final timings. Raw scripts,
binaries and logs are under `/tmp/mesh-w6/`.

| NVIDIA completed-frame mean, range across nine samples | Before | After |
| --- | --- | --- |
| Settings full | 2.325–3.693 ms | 2.247–2.513 ms |
| Frosted panel | 1.485–1.816 ms | 1.377–1.470 ms |
| Small widget | 0.879–1.183 ms | 0.617–0.722 ms |
| Text full | 2.318–2.936 ms | 2.394–2.639 ms |
| Text line | 0.795–0.899 ms | 0.332–0.386 ms |
| Assets full | 1.483–1.730 ms | 0.798–0.900 ms |

| AMD completed-frame mean, range across nine samples | Before | After |
| --- | --- | --- |
| Settings full | 4.872–6.222 ms | 4.144–6.061 ms |
| Frosted panel | 2.535–4.105 ms | 2.029–3.880 ms |
| Small widget | 0.959–1.988 ms | 0.746–1.770 ms |
| Text full | 3.355–4.999 ms | 2.498–5.129 ms |
| Text line | 0.887–1.625 ms | 0.480–1.554 ms |
| Assets full | 2.144–3.705 ms | 1.605–3.752 ms |

AMD ranges overlap; no AMD latency improvement is claimed. All workloads pass
the existing worst-mean and frame-p90 budgets (16.67 ms full, 12 ms partial)
on both GPUs with zero warm GLES bitmap transfers. NVIDIA small-widget, line
and asset means improve; full Settings/text ranges overlap.

The in-binary `scene_preparation_profile` compares the original uncached path
with the production cache: translucent 6×6 boxes on an 8px grid, a 256×256
logical scene at scale 1.25 (320×320 device). Four warmups; three samples ×
120 recordings per invocation, repeated three times on core 2. Mean preparation
ranges: 16 siblings 0.0042–0.0061 → 0.0026–0.0031 ms; 1,024 siblings
0.3341–0.3891 → 0.1675–0.2009 ms. Warm frames record zero node operations and
reuse 17 / 1,025 references. This fixture measures preparation, not GPU replay.

**Measured corrections.** The first prototype rebuilt a clean ancestor's paint
payload when a descendant changed: the gate found two recorded nodes instead
of one. Preserving valid ancestor payload identity fixes it. Initial picture
composition also inlined small records; the actual scene-op gate required frozen
drawable references. Before the atlas-publication invalidation, NVIDIA assets
regressed from 1.375–1.500 to 2.914–3.383 ms/frame across nine samples of the
same hardware fixture: cached standalone images prevented warm atlas use.
Publishing pages now invalidates those recordings; final results are above.
The rejected intermediate binary/logs are in `/tmp/mesh-w6/pre-atlas-fix/`.

**Verified.** Final GPU-feature renderer release suite: 339 passed / 19 ignored,
versus baseline 334 passed / 18 ignored. Exported-image visual gate passes on
both GPUs under the existing tolerances, including complete and partial damage.
Production shell `cargo check` passes. The shell candidate before the final
atlas/drawable correction has 934 passed / 42 failed / 31 ignored, identical to
its starting failure set; final shell regression validation follows below.
Rust formatting, shell syntax and whitespace checks pass. Ownership,
architecture/profiling guides, backlog and status are updated. The shared
pipeline design remains linked for its remaining annotation, binding-delta,
path-sharing and live-workload work.

**Final shell validation, same W6 candidate.** Rebuilt release shell with the
atlas-publication and frozen-drawable corrections: 934 passed / 42 failed /
31 ignored, with exactly the starting failure names (none added or removed).
`complete_scene_frames_match_raster_at_fractional_scale`,
`transition_and_lifecycle_frames_visit_only_changed_nodes` and
`retained_change_paths_cover_geometry_and_overlapping_subtrees` each pass with
`MESH_VERIFY_RETAINED=1`. Final logs are `/tmp/mesh-w6/final-shell-tests.log`
and `/tmp/mesh-w6/final-shell-gates.log`.

## 2026-10-22 — P2 keyed-list hover diagnostics and CPU glass raster context

`working tree after 470fb285` · area: keyed binding restyle scope, runtime style diagnostics, glass CPU timing

Patched binding IDs explicitly join the restyle targets, including patches
without a STATE invalidation. The existing interaction collector already carried
those IDs on ordinary hover frames. The remaining live dock full resolution was
in runtime style diagnostics: intervening animation generations broke its
consecutive-generation condition and made each hover patch diagnose the whole
1,877-node tree. Diagnostics now reuse the exact path-validated restyled set when
rules, props, container and structure are unchanged. Global changes keep the full
path. The test-only full-frame switch now forces actual full style resolution,
not just a full-tree ID-filtered traversal.

**Gate.** `keyed_list_hover_restyle_visits_scale_with_affected_items`, registered
in `tools/check-performance`, moves over a keyed list at 16 and 1,024 items.
Hovered and neighboring classes change inherited text color. An unpatched
pointer-leave frame changes opacity and advances the retained generation between
diagnostic updates, reproducing the animation-generation gap. Four hover steps
have exactly the same `(restyle_scan, style_resolve)` counts at both sizes:
`(23,25), (30,33), (30,33), (44,49)`. Every frame matches a full-restyle twin's
computed styles and pixels; `MESH_VERIFY_RETAINED=1` finds no missing updates.

**Timing.** AMD Ryzen 7 7840HS, release (thin LTO, one codegen unit), CPU Skia,
`taskset -c 2`, desktop in use. `glass_dock_hover_animation_profile`: 10 pinned /
150 installed apps, 1,877 nodes, 2880×180 scale 1, three fresh processes per
side interleaved, three 60-step sweeps per process, 16 ms sleeps outside timing.
Before is the pre-edit executable saved from the workspace's release artifacts,
not a fresh rebuild of HEAD; possible pre-existing artifact/source drift means
these timings are comparative evidence, not a commit-isolated speedup claim.

| All nine sweeps | Saved executable | Final candidate |
| --- | --- | --- |
| mean ms/frame | 10.747–11.895 | 5.579–8.176 |
| p50 ms | 6.744–8.289 | 4.944–7.790 |
| p90 ms | 26.750–34.453 | 8.436–12.185 |

Steady sweeps (runs 1–2 in each process) resolve about 313.4 styles/frame before
and 1.9 after. The candidate's first sweep includes one full diagnostic pass
while its initial global inputs settle (33.4 resolutions/frame averaged over
that sweep). An IDs-only intermediate did not fix diagnostics: nine sweeps still
resolved 313.4–313.8 styles/frame, with mean 10.371–12.015 ms versus the saved
executable's 10.078–11.770 ms in that earlier interleaved batch. The complete
fix, rather than further cascade scoping, removes the repeated whole-tree work.

**CPU glass fixture.** `glass_dock_cpu_raster_timing_profile`, also registered in
`tools/check-performance`, uses the shipped dock at the live 2880×114 size,
scale 1, bottom-aligned at `(0,1686)` on a 2880×1800 output. It loads an
output-sized nonuniform BMP (or `MESH_BENCH_WALLPAPER`) and supplies the real
`PaintContext`/`BackdropFrame`, compositor blur policy, and deferred
`SurfaceCanvas`/`RasterReplay::run` boundary. Service state is delivered after
mount. Direct/deferred snapped-animation pixels must match exactly; removing
the output backdrop must change them. Timed transitions retain wall-clock pacing,
and only requested frames are sampled. There is no hardware-independent latency
ceiling.

Same release build and CPU pin, three 60-step sweeps per mode, modes run serially
in fresh processes (not interleaved). Means across sweeps, milliseconds/frame:

| Fixture mode | Total | Preparation/input | Deferred replay |
| --- | --- | --- | --- |
| output backdrop, deferred | 35.445–39.760 | 4.059–4.534 | 31.355–35.448 |
| zero-output context, deferred | 6.624–7.319 | 4.443–4.699 | 2.169–2.630 |
| output backdrop, direct | 30.650–39.725 | 30.647–39.722 | 0 |

The backdrop control exposes the expensive raster branch absent from the visit
fixture. This synthetic wallpaper and compositor-free replay do not establish
pixel identity with a user's live desktop or reproduce the earlier live 19–21 ms
measurement exactly. No Wayland presentation is included. Preparation includes
input/scripts and recording, so the direct mode includes its raster there.

**Validation.** Release shell suite: 976 passed / 32 ignored, zero failures.
The new gate passes in release and debug with the retained completeness verifier;
existing patch restyle/layout gates pass with it too. All three CPU fixture modes
pass their pixel/effect checks. Performance-tool tests: 6 passed; shell script
syntax and targeted Rust formatting pass. Debug full suite: 975 passed / 32
ignored / one failure, `load_frontend_components_respects_disabled_debug_inspector`;
it also fails alone in the pre-change debug executable. No pending planning note
became orphaned. Both completed backlog items are removed; the broader pipeline
note remains linked because its other work is open.

## 2026-10-23 — Animation sampling moved before layout

`working tree after ca8b18d1` · area: style animation pass ordering

**Defect.** `finalize_tree` laid out the tree before paint ran the style
animation pass, so every layout-affecting sample (width, padding, …) was laid
out one frame late, and a transition starting on a keyed-list patch frame
painted its end state for one frame before snapping back. Glass-bar workspace
switch, release, scale 1, 16 ms paint pacing, dot widths per frame:
before `[13,42] → [42,13] → [21,34] → [17,38] → … → [13,42]`; after
`[42,13] → [22,33] → [18,37] → [16,39] → [15,40] → [14,41] → [13,42]`.
Single-run frame times from that probe: patch frame 8.7 → 7.8 ms, animation
frames 4.6–5.6 → 3.3–3.8 ms (one run; not a gate).

**Change.** Paint hands the pass inputs to `finalize_tree`, which samples after
restyle and before layout, and forces layout when a sample changed geometry.
Layout positions still round to whole logical pixels.

**Gates.** `tools/check-performance`: all pass except four that fail identically
without the change. Three runs each, release, same machine, desktop in use,
stashed baseline vs change: `d9_scroll_p90_ms` 36.0–37.5 vs 34.8–42.2;
`d9_glass_dashboard_open_p90_ms` 105.3–130.6 vs 90.1–129.9;
`affected_template_eval_speedup` 2.19–2.33 vs 2.12–2.20 (slightly lower,
overlapping); `settings_scroll_shifted_fraction` 0 vs 0. Shell suite 986 passed
/ 32 ignored / 1 existing failure; animation, glass, keyed and hover tests pass
with `MESH_VERIFY_RETAINED=1`.

## 2026-10-23 — Settings scroll shifts again; momentum snaps to device pixels

`working tree after 82bc82ab` · area: scroll-shift planning, momentum scrolling

**Defects.** `settings_scroll_shift_matches_full_paint` and the
`settings_scroll_shifted_fraction` gate had failed since Settings adopted the
glass material: (1) a compositor `backdrop-filter` beneath the page viewport
vetoed every shift although it paints nothing without an in-surface read
region; (2) the glass rim (`ApplyBackdropRim`) beneath it also vetoed; (3) once
shifting, `avoid_arc_edges` grew every replay band to the whole viewport,
because arc rows/columns used unclamped `9999px` pill radii (arcs like
240–10,239); (4) momentum offsets were fractional, so momentum frames replayed
the full viewport.

**Changes.** Backdrop regions are stored before shift planning; a compositor
backdrop with no read region is skipped; a rim anchors bands of
`max(radius, 3) + 2` px on each side; arc extents use CSS-scaled used radii;
momentum keeps an unsnapped position and publishes offsets rounded to device
pixels (clamped edges stay exact).

**Measured.** `d9_settings_scroll_frame_gate`, release, 920×900, scale 1, 60
finger + 30 momentum frames at 16 ms pacing, desktop in use:

| | shifted frames | p50 | p90 |
| --- | --- | --- | --- |
| before (3 runs) | 0 | 31.3–43.2 ms | 34.8–54.3 ms |
| shift planning fixed, arcs unclamped (1 run) | 60 finger | 31.7 ms | 44.0 ms |
| arcs clamped (1 run) | 60 finger | 7.1 ms | 48.9 ms |
| momentum snapped (1 run) | 60 finger + 21 momentum | 6.8 ms | 7.9 ms |

Gates now pass: `settings_scroll_shifted_fraction` 1.0, `d9_scroll_p90_ms` 7.9
(budget 16.7). The parity test compares every shifted frame with a full paint.
Shell suite 987 passed / 0 failed / 32 ignored (first fully green run); renderer
335 passed serially (the parallel `prepared_scene` flake is in the backlog).

**Remaining failing gates, diagnosed.** `d9_glass_dashboard_open_p90_ms`: warm
open is ~57 ms, of which CPU raster of glass primitives is 42–44 ms; cold
samples push p90 to 90–131 ms. `affected_template_eval_speedup` (needs 4.5×,
measures 2.2–2.3×): full-template control is now 1.13–1.16 s per 100 updates
(was ~7.0 s on 2026-09), selective 0.51 s (was ~0.62 s). The ratio fell because
full rebuilds got faster. Per patch frame, annotation, layout write and display
build each still visit all 1,028 nodes, which is the open P2 item.

## 2026-10-23 — P2: scoped annotation survives layout-class patch frames

`working tree after 16d95ed2` · area: runtime annotation, overflow measurement

**Change.** Runtime annotation measures overflow before layout, so every frame
that ran layout dropped its stored `RuntimeAnnotationInputs` and the next frame
walked the whole tree. After layout on a restyle frame whose layout reports its
changed nodes, `refresh_overflow_paths` now re-measures those nodes and their
ancestors (deepest first, reading other children's stored extents) and the
inputs are kept. This also fixes a one-frame-stale scroll extent: a frame that
grew scrolled content reported the old `max_y` until the next frame.

**Measured.** `affected_template_eval_beats_full_rebuild`, release, 100 one-field
updates over a 1,027-node column, desktop in use, three runs each:

| | annotation visits / patch frame | selective total | full-template control |
| --- | --- | --- | --- |
| before | 1,028 | 505–512 ms | 1,128–1,158 ms |
| after | 2 | 472–494 ms | 1,122–1,148 ms |

`affected_template_eval_speedup` 2.22–2.29 → 2.27–2.44 (gate needs 4.5, still
fails). Layout write and display build still visit 1,028 nodes per patch frame:
each dirty ancestor iterates all its children, and Taffy relays out the column
although the patched text keeps its size (backlog P2).

**Validation.** New test `layout_patch_remeasures_scroll_extents_without_a_full_annotation`
fails before the change. `container_size_restyle_preserves_runtime_and_local_state`
asserted a scroll offset that only survived because of the stale extent (its
text shrank to fit, so nothing overflowed); its text now keeps `flex-shrink: 0`
and the test passes before and after. Shell 988 passed / 0 failed, also with
`MESH_VERIFY_RETAINED=1`; interaction 51 passed.

## 2026-10-23 — Gate run after the scroll and annotation changes

`tools/check-performance` at 639d4dd7: 26 pass, 3 fail. `d9_scroll_p90_ms` 9.7
(was failing at 35–42). Failing: `d9_glass_dashboard_open_p90_ms` 100.2,
`affected_template_eval_speedup` 2.19 (both diagnosed above) and
`d9_glass_dock_frame_p90_ms` 18.7. The dock gate is noise at its edge, not a
regression: `d9_glass_dock_animation`, release, three runs each, 639d4dd7
16.0–20.1 ms versus ca8b18d1 (before today's animation and annotation changes)
17.4–19.7 ms; the morning run passed at 15.8.



## 2026-10-23 — P2: preserve layout for equal-size text patches

`working tree after 8e8b85f5` · area: retained text measurement, sparse layout

**Change.** Each retained text context records at most 16 measurement probes,
including width constraints, known dimensions and the exact size returned to
Taffy. Stable-tree text-only leaf patches replay those probes with the new
content before invalidating Taffy. Equal outputs preserve its caches and live
geometry, while publishing the new text context for subsequent layout. Font,
language or shaping changes, changed layout styles, changed measurements,
incomplete probe history, resizing and resource revisions use normal layout.
The synthetic unchanged surface-root snapshot is omitted from synchronization.
The initial raw-shaping-size comparison was too conservative: known dimensions
and intrinsic-width ceiling can make Taffy's outputs equal despite different
raw widths. The final comparison uses those exact outputs.

**Measured.** AMD Ryzen 7 7840HS, default-feature release with thin LTO and one
codegen unit, desktop compositor running. `affected_template_eval_beats_full_rebuild`:
100 alternating one-field audio updates over 1,027 authored nodes (1,028 including
the surface root), 640×160 CPU paint. Three interleaved before/after samples,
using the default-feature executable saved before editing; no builds or other
tests ran during these samples. The fixture also alternates selective/control
ordering within each sample and checks final pixel parity.

| | before | after |
| --- | --- | --- |
| selective total / 100 updates | 552.864–578.760 ms | 308.418–317.769 ms |
| full-template control / 100 updates | 1,198.879–1,227.000 ms | 1,158.253–1,237.959 ms |
| `affected_template_eval_speedup` | 2.071–2.219× | 3.645–3.999× |

The existing 4.5× gate **still fails**; its baseline and tolerance are unchanged.
Layout writes/extents/fit visits are zero for steady equal-size patches at both
16 and 1,024 siblings. Display building still examines siblings; that and
sparse geometry-changing write-back remain in the P2 backlog. The glass dock
and dashboard budgets were not changed.

**Validation.** Elements: 311 passed / 7 ignored. Full default-feature debug
shell suite, serial with `MESH_VERIFY_RETAINED=1`: 989 passed / 32 ignored.
The new shell regression also passes in release and checks each frame's pixels
against a full rebuild. Element parity covers natural, wrapping, flex-shrunk and
nowrap text at both sibling counts, growth and shrinkage, fractional widths
with equal rounded sizes, and a later ancestor resize. Both regressions are
included in `tools/check-performance`. Elements clippy completed with existing
warnings and no findings in the new implementation. Live UI inspection was
unavailable because no MESH shell was running in the session.


## 2026-10-24 — P2: sparse command updates and transactional binding patches clear the template gate

`working tree after 8e8b85f5` · area: retained display storage, interaction reuse,
template patch transactions

**Changes.** Stable text/semantic frames replace ordinary node commands through
retained paths and a persistent command tree with fanout bounded at 16. All
changed nodes must own a single ordinary command and preserve visual bounds;
scroll scopes and other command shapes retain the conservative rebuild path.
Ancestor sequences are patched coherently, clean subtree caches remain present,
and unchanged coverage, effect metadata and immutable frame snapshots are shared.
Text-only binding frames also skip focus-scope discovery, disclosure discovery
and interaction reconciliation after checking every reported dirty path for
unchanged style, state, geometry and non-text attributes. Pending menu focus
still requests its refresh.

These changes alone were not accepted as a reliable gate pass: an earlier
three-run check of the pre-staging version ranged 4.364–4.675× against 4.5×.
A CPU-clock profile then showed `try_patch_template_writes` copying sibling
`WidgetNode`/`ComputedStyle` data through `SharedWidgetChildren::deref_mut`.
Its rollback tree clone made each ancestor child vector shared before mutation.
The final transaction evaluates bindings on clones of only the target nodes,
checks all expression failures before publication, then commits sorted parent
paths before descendants. Failure leaves the live tree untouched. Genuine
external tree sharing keeps its existing copy-on-write semantics.
The profile is under ignored `profiles/2026-10-23-text-patch/` (1,999 Hz
`cpu-clock:u`, DWARF call graph, 3,489 samples); it was diagnostic, not a timing
sample in the table below.

**Measured.** AMD Ryzen 7 7840HS, default-feature release, thin LTO and one codegen
unit, desktop compositor running. `affected_template_eval_beats_full_rebuild`:
100 alternating one-field audio updates (20/21), 1,027 authored nodes in a column
(1,028 including the surface root), 640×160 CPU paint. Three round-robin samples
of each saved intermediate executable and the final executable, with no builds
or other tests running. Each fixture also alternates selective/control order
within a sample and checks final pixel parity.

| Version | selective / 100 updates | full control / 100 updates | `affected_template_eval_speedup` |
| --- | --- | --- | --- |
| equal-size layout reuse, before this continuation | 312.242–344.314 ms | 1,184.503–1,254.401 ms | 3.440–4.017× |
| plus sparse display commands | 251.003–273.928 ms | 1,148.770–1,170.011 ms | 4.194–4.601× |
| plus interaction-input reuse | 238.922–250.203 ms | 1,133.595–1,158.149 ms | 4.531–4.847× |
| plus staged binding transaction | 90.483–94.535 ms | 1,105.574–1,139.434 ms | 11.695–12.363× |

All three final samples pass the unchanged `affected_template_eval_speedup`
threshold: baseline 6.0, tolerance 25%, minimum 4.5×. This is an absolute reduction
in selective update cost; the full-template control also gets slightly faster.
The glass dock/dashboard budgets and `config/performance-baseline.tsv` were not
changed. The full glass workload sweep was not rerun.

**Structural checks.** At 16 and 1,024 siblings, repeated equal-size service
updates write no layout geometry, rebuild at most three display nodes (text and
semantic ancestors), preserve the parent's child-vector allocation, and perform
zero focus-scope/disclosure refreshes or interaction reconciliations. The
standalone renderer checks one/two changed text leaves with clipping, opacity
and blur ancestors, exact full-command/coverage parity, retained old snapshots,
and a later ancestor rebuild. Persistent sequence replacements preserve clean
branches and do not grow storage depth across repeated updates. Safety checks
reject disabled/reference/style/state/geometry/ancestor-policy changes from the
interaction reuse path. Parent-and-child bindings and expression-failure
atomicity have separate regressions. Structural/safety checks are included in
`tools/check-performance`.

**Validation.** Full default-feature debug shell suite, serial with
`MESH_VERIFY_RETAINED=1`: 991 passed / 32 ignored. Renderer: 337 passed / 13
ignored; interaction: 51 passed. Release narrow-script group with retained
verification: 20 passed / 1 ignored, including pixel parity, transactional
failure and parent/child commits. Renderer clippy completed with existing
warnings and no findings in the new implementation; touched Rust formatting and
`git diff --check` are clean. Live UI inspection remains pending.

**Left open.** Geometry-changing sparse layout write-back, other display command
shapes, shared dirty-path prefixes and write-time keyed-list deltas remain in the
single backlog. The broader pipeline design stays linked there.


## 2026-10-24 — P2/P3: geometry patches, shared path prefixes, sync-time keyed deltas

`working tree after 8e8b85f5` (on top of the uncommitted 2026-10-23/24 P2 work)
· area: sparse layout write-back, display entries and commands, path
resolution, keyed lists

**Changes.**
- *Geometry-changing patches.* Taffy's rounding pass visited every node on each
  layout; trees now disable it and write-back rounds only the nodes it projects,
  matching Taffy exactly (relative locations; sizes at cumulative unrounded
  edges, carried in the projection). Sparse display entries accept geometry
  and clip changes when no changed node with children has a scaling or rotating
  transform, so clean entries and recorded parent transforms stay valid. The
  sparse command patch now replaces moved single-command nodes too, deriving
  each world transform and clip from frames along the retained path. When
  bounds move, it updates ancestor coverage, child unions and spans in place;
  this requires single-command ancestors. A shrink that gives up an edge of
  its parent's child union re-unions that parent's children, skipping
  pre-clipped children. Boxes that clip or scale children, layer/scrollbar
  ancestors, scroll viewports and pruning transitions keep the rebuild.
- *Shared prefixes.* `FrameSnapshot::live_nodes`/`live_paths`, the batch
  index and the command patch sort targets and step through each shared prefix
  once; `for_each_node_at_paths_mut` does the same for mutable callers
  (annotation, diagnostics, binding commits).
- *Keyed deltas.* State sync already converts and compares each compound
  global; it now records which array items differ when the length is kept.
  Lists whose source is a plain member, not shadowed by an enclosing loop local,
  read the member from state and compare and key-check only those items.
  Consuming a delta drops memoized values of expressions reading the member;
  without that, a later rebuild painted first-render colors (caught by the new
  regression before landing).

**Workloads.** New `geometry_patch_frame_timing_profile`: 200 handler+paint
iterations per case, 320×100 CPU paint, keyed column of N items (`clean_column`:
4-item column beside an N-item column; `text_width`: middle text grows
2→12 chars; `box_width`: middle box 10↔20px; `box_height_last`: last box
1↔3px; `box_height_first`: first box 1↔3px, so every sibling moves). Most of
the 1,024 items are pre-clipped below the 100px surface in this shape.
AMD Ryzen 7 7840HS, default-feature release (thin LTO, one codegen unit),
`taskset -c 2`, desktop compositor running. Three interleaved runs per side;
the before binary is the saved build of the tree at session start (same probe).

| N = 1,024 (mean µs) | handler before | handler after | paint before | paint after |
| --- | --- | --- | --- | --- |
| `clean_column` | 138–235 | 138–142 | 817–1,186 | 232–243 |
| `text_width` | 2,396–2,472 | 1,041–1,094 | 3,284–3,499 | 2,320–2,372 |
| `box_width` | 2,306–2,336 | 1,005–1,047 | 2,037–2,116 | 1,222–1,303 |
| `box_height_last` | 2,353–2,489 | 1,000–1,018 | 2,129–2,366 | 1,205–1,274 |
| `box_height_first` | 2,974–3,054 | 1,350–1,400 | 11,768–12,240 | 11,378–11,447 |

At N = 16 handlers drop 73–83 → 57–59 µs and paints are unchanged
(`clean_column` 155–310 → 143–153). Per-paint visits at N = 1,024, before → after:
display entries 1,027–1,032 → 0 in every case except `box_height_first`;
keyed item compares 1,024 → 1; annotation steps 4,103 → 2,055 when every
sibling moves; `clean_column` display ancestors 15 → 10 and builds 8 → 4.
Layout write-back (1,027) and overflow annotation (~1,032) still visit every
child of the re-laid-out parent, and handler sync still converts the whole list
(~1 ms): both are in the backlog. With every item on screen
(`MESH_GEOMETRY_VISIBLE=1`, 320×1100, after only), paint means at 16 → 1,024 are
`clean_column` 142–293 → 240–370, `box_width` 140–144 → 1,502–1,576 and
`text_width` 217–294 → 2,278–2,383 µs. The remaining growth is Taffy's flex pass
over the parent's children, text remeasurement as the column width changes,
write-back and annotation; display work is constant (gate below).

**Existing gates.** `affected_template_eval_speedup` 11.44–11.72× → 11.64–12.44×
(3 interleaved runs; threshold 4.5×). D9, 10 alternating rounds, p90 metric
range (median): dashboard open 55.4–83.6 (64.0) → 66.8–92.0 (73.2) ms; dock frame
14.4–20.7 (16.0) → 15.8–19.3 (17.0) ms; bar clock tick 4.54–5.52 (4.82) →
5.00–6.11 (5.48) ms. Service update, hover and popover open overlap (5 rounds).
**This wall-time increase is not added work:** dashboard open executes
4.595 G user instructions in both binaries, and clock tick goes 2.648 G → 2.437 G.
User cycles rise 2.55–2.70 G → 2.95–3.02 G, all of it inside unchanged Skia
raster-pipeline stages (`copy_2_slots_unmasked` 11.7% → 15.8% of samples). In
both rebuilt binaries those stage functions sit 32 bytes off their previous
64-byte alignment. A build with temporary diagnostic env toggles had the same
alignment and cycles. Treat CPU-raster D9 differences of this size between
relinked binaries as code-placement noise unless instruction counts move.
Budgets and `config/performance-baseline.tsv` are unchanged.

**Structural gates** (added to `tools/check-performance`):
`geometry_patch_frames_scale_with_the_change` (16 vs 1,024 visible siblings;
display entries 0 in release, equal display builds, retained/layout sync and
keyed compares, rect/pixel/retained parity with a full-rebuild twin);
`keyed_list_item_writes_compare_only_written_items` (compares 1/2/1 for one,
two and reassigned items at both sizes; key change and resize rebuild; a later
structural rebuild must not read a stale memoized list);
`geometry_command_patches_skip_siblings_and_match_full_build` (commands, spans,
layers and subtree coverage equal a full build under plain, clip and opacity
roots); `display_list_rebuilds_descendants_only_when_a_moved_parent_defines_their_space`
(replaces `display_list_rebuilds_descendants_for_layout_dirty_parent`, which
asserted rebuilding unscaled children whose commands are unchanged);
`write_back_rounding_matches_taffy_rounding`; `live_paths_step_through_shared_prefixes_once`.

**Validation.** Shell release suite with `MESH_VERIFY_RETAINED=1`: 992 passed before
and after (identical failure sets, none). Full debug shell suite, serial, retained
verification: 994 passed / 34 ignored. Render 337, elements 313, scripting 364,
frontend 92, interaction 51. All 46 `cargo test` gate lines in
`tools/check-performance` pass. Clippy reports no findings in the new code.
The probe also found the stale structural text measurement recorded in
[October](2026-10.md). Profiles are under ignored `profiles/2026-10-24-geometry/`.
Not checked in a live shell.

## 2026-10-24 — glass first-open investigation (wallpaper picker, launcher)

`a163218a` + uncommitted `glass_first_open_profile` · area: surface show, first paint

**Report.** Opening the app launcher or the wallpaper picker took ~2 s.

**Method.** Live `tools/profile-shell session` capture of the `glass` profile
(Hyprland, AMD 780M, eDP 2880×1800 at scale 1, GPU scene worker), toggling
`@mesh/glass-wallpapers` 4× over IPC 1.5 s apart:
`profiles/session/20261024-105446` (`profiling` build). The same IPC script ran
against `target/debug/mesh-shell` (what `cargo run` builds), with the log kept
only in scratch. Times run from the IPC `toggle_surface` to the surface's
first pointer enter (mapped). Single sessions, so the numbers are indicative.

| Build | First open | Later opens |
| --- | --- | --- |
| debug | 1.28 s (renders 684 + 531 ms) | ~80 ms |
| profiling (release opt) | ~125 ms (renders 48 + 44 ms) | ~30 ms (16 ms render + ~10 ms GPU scene) |

Most of the reported 2 s is the debug build. In release the first open is
still 125 ms. Sampling the UI thread during the first release open gives
34 samples at 499 Hz (~68 ms):
`draw_box_shadow_impl` 8, `draw_linear_gradient_command` 8 (rounded-gradient
image cache), `raster_bitmap_variant` via
`raster_file_variant_on_render_thread` 7 (synchronous decode + Lanczos3 resize
+ per-pixel copy of the card thumbnails), and the rest in style/tree build.
The `icon_image_raster` stage (24 + 20 ms release, 956 + 737 ms debug) is that
synchronous file raster path. Each show renders twice, at the pre-configure
size and again after configure, and each render runs `tree_build` twice
(~3 + ~2 ms on later opens).

*Rejected hypothesis:* icon-font glyph rasterization. A scratch bench
(release, Material Symbols Rounded 15 MB, 8 glyphs at 20 px with four axes)
takes 0.03–0.05 ms per batch. Hinting off and a shared `ScaleContext` save
~0.01 ms. `rasterize()` with the cache cold takes 0.2 ms. It is not the cost.

`glass_first_open_profile` (offline, release, CPU raster, 5 rounds): launcher
open 41–74 ms with 150 apps (1,877 nodes), picker open 71–104 ms at 2880×1800,
almost all glass primitives in CPU raster. That does not represent the GPU live
path, so treat it only as a harness for the synchronous stages. The launcher
was not opened live, because no IPC command can open it. Follow-ups are in
the backlog under "Live glass session".

## 2026-10-24 — glass first open: off-thread file icons, GPU-native glass primitives, single-render show

`7ce4d1ba` + working tree · area: resource broker, Skia backend, surface show,
idle prewarm, glass launcher. Follows the first-open investigation above.

**Changes.**
- *File icons and images.* A cache miss no longer decodes, resizes and copies
  on the frame (`raster_file_variant_on_render_thread`). It queues the worker
  job and paints nothing; the job's completion repaints the requesting
  component. A submission the broker rejects (queue or byte budget full)
  subscribes the consumer to the next settled job, so 150 launcher icons
  against a 128-job queue still all arrive. Only when no worker can ever run
  the job is the file rasterized on the frame. Bitmap reductions of 2x and
  more use `imageops::thumbnail` instead of Lanczos3.
- *GPU-native glass primitives.* While recording a GPU scene, blurred box
  shadows draw as a mask-blurred rrect and rounded gradients as the gradient
  under an anti-aliased rrect clip. The per-size CPU image caches remain for
  CPU raster, where they keep damage-clip determinism and blur cost bounded.
- *Show renders once.* Showing a hidden surface restyles its retained tree
  (`INTERACTION_RESTYLE`) instead of `TREE_REBUILD`. A layer surface that has
  painted before (shown or prewarmed) sends its configure on the first pass
  and paints only after the compositor answers. Top-level surfaces no longer
  paint an entering frame: the follow-up frame already dropped the transition
  bootstrap and snapped to rest, so the entering frame was rebuilt, painted at
  an unconfigured size and never presented. A one-shot flag keeps that snap.
  Promoted popups keep their entering frame; their settle frame restyles
  instead of rebuilding. Auto-focus is seeded from the retained tree before the
  style pass, so it no longer raises a second pass.
- *Idle prewarm.* One second after startup, whenever the loop expects to sleep
  at least 50 ms, one never-shown hidden layer surface is painted into a canvas
  that is never presented (CPU canvases only record; replay is skipped). Its
  first show then takes the retained path, and its icons and thumbnails were
  queued while idle.
- *Launcher.* `{#if grid}` builds only the active view and `{#if app.has_file}`
  only one art node per app.

**Measured.** AMD Ryzen 7 7840HS, release (thin LTO, one codegen unit),
`taskset -c 2`, desktop compositor running. Baseline is a worktree of
`7ce4d1ba` with the same test-only harness changes; three interleaved runs
of each binary.

| Workload | Before | After |
| --- | --- | --- |
| glass dock nodes with 150 apps (launcher closed) | 1,877 | 676 |
| launcher open: dock paint (rounds 1–4) | 2.6–3.7 ms | 1.1–2.4 ms |
| launcher open p50, `glass_first_open_profile` | 63.9–68.0 ms | 50.0–69.8 ms |
| picker open to first resting frame, p50 | 80.0–86.5 ms | 75.2–91.0 ms |
| picker open stages: tree_build / style / layout | 1.47 / 0.20 / 0.063 ms | 0 / 0.002 / 0.012 ms |
| re-show through the shell (testing backend): configures / rebuilds / renders / paints | 1 / 2 / 2 / 3 | 1 / 0 / 1 / 1 |
| `d9_glass_dashboard_open` p90, 5 interleaved runs | 57.3–83.0 ms | 63.9–88.0 ms |
| bitmap thumbnail, 2560×1440 PNG and 3840×2160 JPEG → 264×165 | Lanczos3 41.7–89.5 ms | `thumbnail` 5.5–12.0 ms |

The thumbnail diff is a mean of 0.81–1.42/255 per channel. Open totals in the
offline harness are dominated by CPU glass raster (launcher popup paint
36–81 ms) and overlap. That harness rasterizes icons synchronously (`cfg(test)`)
and never records a GPU scene, so it cannot show the first two changes; the
investigation attributed 7 + 8 + 8 of 34 first-open UI-thread samples to them.
The re-show row is from `reshown_glass_surface_reuses_its_tree_and_paints_once`
(before: the same probe on the old path). D9 differences are within the CPU
raster code-placement noise noted earlier this month. Budgets and
`config/performance-baseline.tsv` are unchanged.

**Validation.** Full default-feature debug shell suite, serial with
`MESH_VERIFY_RETAINED=1`: 997 passed / 35 ignored. Renderer: 337 passed; the
two `prepared_scene` cache tests that fail under parallel execution fail
identically at `7ce4d1ba` and pass alone. New:
`prewarmed_glass_surface_first_show_paints_once`,
`rejected_requests_repaint_after_the_next_settled_job`. Not checked in a live
shell; that measurement is the remaining backlog item.

## 2026-10-24 — Settings scroll: every frame restyled the page twice

`eae4dd10` + working tree · area: shell render loop, surface size observation

**Live symptom.** Scrolling Settings → Appearance (glass profile, release
`profiling` build, Hyprland, eDP 2880×1800 at scale 1, 120 Hz, GPU scene
worker) lagged. `profiles/session/20261024-125601`: during 171 presented
Settings frames, `total_surface_render` was 34.0 ms p50 / 40.6 ms p90 / 94.9 ms
max. There were 342 paints (two per frame), and each pass walked all ~624 nodes through
restyle (4.7 ms mean), layout (1.9 ms), animation sampling, annotation,
accessibility and retained sync.

**Cause.** A second capture logged the call site of every STYLE/LAYOUT
invalidation (`profiles/session/20261024-132147`, temporary instrumentation,
since removed). Each frame called `observe_surface_size` twice from the render
loop. The top of the loop read the shell's surface record, which is already
content-sized (920×700), and passed it through `content_size_for_target`,
which subtracts the tooltip overlay reserve as if it were the compositor's
padded size (920×500). The configure path later in the loop restored 920×700.
Each change invalidated STYLE|LAYOUT|PAINT|METRICS, and the dirt the first
pass left asked for an immediate second pass. Any surface with both axes
measured and a reserve was affected. Spanning surfaces (width 0) took the
compositor branch and were not.

**Fix.** Only the compositor's size is converted to content size.

**Offline evidence.** The existing `d9_settings_scroll_frame_gate` drives the
component directly and could not see this. The testing presentation backend
now reports acked configure sizes when asked (`testing_report_configured_sizes`),
as Wayland does. `settings_scroll_frames_through_the_shell_stay_paint_only`
scrolls Settings through the shell runtime and fails before the fix (a
relayout on every frame) and passes after (at most the first frame's
scroll-ownership relayout; one paint per presented frame). The gate also takes
`MESH_SCROLL_GLASS=1`. With the glass material, offline CPU-raster scroll frames
are paint-only but cost 30–40 ms in release, dominated by glass
raster. That is not the live GPU path. Live after-numbers are not yet captured.

**Validation.** Shell suite, serial with `MESH_VERIFY_RETAINED=1`: 998 passed /
35 ignored. Presentation tests pass.

## 2026-10-24 — live Settings scroll recapture; stuck popover exit; glass rim band

`b52dedf6` + working tree · area: child-surface lifecycle, CPU glass rim raster

**Live Settings scroll after the size-flip fix.** Same setup as the entry
above (glass profile, `profiling` build, Hyprland, eDP 2880×1800 at scale 1,
120 Hz, GPU scene worker), `profiles/session/20261024-141319`, built before
the two changes below. During the 5.3 s scroll, 388 Settings frames had
`total_surface_render` 2.8 ms p50 / 4.8 ms p90 / 40.7 ms max, with one paint
per frame (589 renders, 590 paints over the session). Before the fix:
34.0 ms p50 / 40.6 ms p90, two paints per frame.

**Glass bar animating every frame.** The earlier "~4/s idle, ~47/s while
another surface scrolls" was a session average, not a steady rate. In
`20261024-125601`, `20261024-132147` and `20261024-141319` the bar rendered
~1/s (the clock) until the control center was opened and its Settings tile
clicked, then ~110/s (~30/s while Settings shared the frame) until shutdown:
9,305 bar renders in 128 s in the last capture, 29% of a core while idle. Each
frame sampled 41 nodes (1,608 `animation_lookup`, 421 `restyle_scan`, 184
`annotation` visits). A temporary log of the live animation set showed the
control-center subtree still `mesh-surface-exiting`, with its key in the bar's
`closing_child_keys`. `onSettings` sets `open = false`, starting the exit, and
~50 ms later the compositor dismissed the popup. The dismissal destroyed the
child; with no requests and no children left, reconciliation took its early
return, which cleared entering keys but not closing keys. Now it clears both.
Regression: `compositor_dismissal_mid_exit_clears_the_closing_key` (fails
before, passes after). Offline replays of clock ticks, title-only `mesh.wm`
updates, `WindowChanged` events and plain dismissals did not reproduce it. Not
re-captured live after the fix.

**CPU glass rim.** On surfaces above windows, `draw_rim` shaded the whole
element rect with the rim SkSL, which the CPU backend interprets per pixel;
~75% of the glass scroll gate's samples were raster-pipeline SkSL stages. The
shader is exactly zero where `dist <= -rim`, so two interior rects (clear of
the top/bottom and left/right corner arcs, radii clamped as the shader clamps
them, 2 px margin) are now clipped out. `rim_band_clip_matches_shading_the_whole_rect`
compares every pixel against shading the whole rect: symmetric, asymmetric,
zero and oversized radii, fractional rect.

Release (thin LTO, one codegen unit), `taskset -c 2`,
`MESH_SCROLL_GLASS=1 d9_settings_scroll_frame_gate` (Appearance, 240 icon
themes + 240 fonts, 60 finger frames + 30 momentum ticks), three runs each:

| | Before | After |
| --- | --- | --- |
| frame p50 | 31.0–32.5 ms | 8.4–8.5 ms |
| frame p90 | 43.1–48.5 ms | 11.8–12.9 ms |
| frames run | 74 | 90 |

Fewer frames ran before because frames overran the 16 ms tick and the momentum
tail ended early. `check-performance --workloads-only` after the change, one
run, all gates pass: `d9_glass_dashboard_open_p90_ms` 28.7, `d9_glass_dock_frame_p90_ms`
11.7, `d9_glass_clock_tick_p90_ms` 8.3, `d9_scroll_p90_ms` 4.3. No interleaved
baseline was taken for those three glass gates; earlier same-day runs were
63.9–88.0 (dashboard) and 16.0–20.1 (dock). The live GPU path draws the rim
in a GPU shader and is not affected.

**Validation.** Shell suite, serial with `MESH_VERIFY_RETAINED=1`: 999 passed /
35 ignored. Render suite, serial: 340 passed / 13 ignored.

## 2026-10-24 — glass bar recording ticks: clean frames no longer rebuild

`71d2bf0d` + working tree · area: component paint path selection

Backlog item: while recording, the glass bar's 1 s `elapsed` update was
reported to rebuild and relay out the whole bar (~920 validation and 184 layout
visits offline). Reproduced in-process with the real `glass-bar` module, a
`mesh.recorder` payload with `recording = true`, and a 16 ms frame loop that
runs due script tasks and paints only when `wants_render()` holds (as
`Shell::render_components` does):

- The timer tick itself was already sparse: one patched text node, retained
  path, 0 `validation`, 0 `layout_build` visits.
- The whole-bar work came from a paint with nothing dirty. `take_dirty_for_paint`
  only allowed the retained path when some dirty flag was set, so a clean frame
  fell through to a full template build: 1,005 `validation`, 184 `layout_build`,
  184 `annotation`, 207 `style_resolve` visits (debug build; visit counts do not
  depend on the build profile). The offline profile that produced the backlog
  numbers painted every tick, and the bar's clock and recorder tasks run on
  separate 1 s deadlines, so every other paint was clean. Live, a clean frame
  can reach `paint` when `wants_render` holds only because of a live animation,
  scroll or child-surface lifecycle; how often that happens was not measured.

Now a clean frame takes the retained path as a paint-only frame: 0 `validation`,
0 `layout_build`. Regression:
`glass_bar_recording_ticks_stay_off_the_rebuild_path` (fails before with the
counts above, passes after). Not measured live; no wall times were taken.

**Validation.** Shell suite, serial: 1000 passed / 35 ignored; serial with
`MESH_VERIFY_RETAINED=1`: 1003 passed / 35 ignored.

## 2026-10-24 — isolate promoted tooltip fade redraws

Area: shell component ticks and child-surface presentation.

Promoted tooltip ticks sample opacity/scale into the retained popup and request
child-only painting. The shell reconciles child targets without painting the
parent when it has no other work. Inline tooltips continue to invalidate their
owning surface. A terminal tick is retained past the animation deadline so the
last sample cannot be stranded; unsupported/dismissed targets discard their
pending paint generation. Existing user edits were preserved.

**Validation.** Test profile (unoptimized + debuginfo), CPU raster: a 120×26
tooltip in a 160×60 canvas, themed 200 ms opacity animation, sampled at 50, 100
and 250 ms. `promoted_tooltip_fade_keeps_parent_clean_and_paints_final_frame`
checks zero parent invalidations across those three ticks, pending child paint
until each sample is drawn, and no remaining render/tick work after the final
sample. It also checks discarded child work and independent parent resource
invalidation. `inline_tooltip_fade_still_invalidates_parent` checks the inline
path. Targeted tooltip and render suites passed. No before/after wall-time or
live-compositor measurement was made; this records redraw correctness, not a
measured latency speedup.

## 2026-10-24 — preserve the bar scene during popup-only animation

Area: component paint and prepared GPU scenes.

Shared-tree popover animation already reports empty parent damage once the
bar's own startup and trigger feedback settle. The scene path nevertheless
started a fresh complete recording and replayed the whole parent selection on
every frame. Empty-damage frames now open no canvas session, retain the complete
parent scene, and emit no parent Paint profiling record. Style/layout, retained
state, child requests and the popup animation still advance; explicit parent
repaint, resource invalidation and nonempty damage retain complete recordings.

**Measured structural work.** Test profile (unoptimized + debuginfo; scene
identity/count proof, not a timing claim), shipped violet-glass calendar and
controls on a 1920×100 glass bar, 58 parent display entries, 21 frames per popup.
Startup keyframes are finished before opening; a 200 ms wait lets the trigger's
180 ms feedback settle while the popup's 420 ms transition continues. Three
baseline runs temporarily restoring unconditional scene recording each produced
21–21 fresh parent scenes per popup despite zero parent damage. Three fixed
runs produced 0–0, with changed child paint generations and nonempty child raster
output. Gate: `glass_popup_animation_preserves_parent_scene`; it also asserts
parent Paint-record counts and that explicit parent repaint replaces the scene.
No GPU worker timing or live-compositor capture was taken.

**Validation.** Glass integration, interaction/reflow (including fractional-scale
scene/raster parity and explicit repaint), and shell render suites; touched Rust
files pass rustfmt.

## 2026-10-24 — timer patches through popover lifecycle; transform-based meters

Area: retained template binding updates; shipped glass-dashboard stats.

Covered binding writes no longer reject the patch path just because a child
is entering or exiting. Retained restyle already restores authored classes and
reapplies lifecycle markers, including when a binding overwrites a class. Root
surface lifecycle, recovery and structural/uncovered expression guards remain.
Dashboard system-meter fills and CPU-history bars now have fixed 92 px / 54 px
layout boxes and bottom-anchored `scaleY` transitions. Value rounding, meter
clamping and the history's 3 px minimum remain in the module.

**Structural measurements.** Test profile (unoptimized + debuginfo; operation
counts, not wall-time speedup claims), three runs before and after:

- `timer_binding_patches_survive_child_popover_lifecycle`: real Luau sleeping
  task, 300×100 surface, two bound text nodes and a bound popup-panel class,
  three ticks each with child entering and child exiting keys. Before: 3–3
  rebuild frames per phase; after: 0–0, three patched nodes per tick, zero
  structural validation visits. Rebuild counts use validation work rather than
  the nominal full-rebuild flag: the old fallback kept SCRIPT_NARROW while
  rebuilding. Both phases preserve new authored classes, apply their lifecycle
  marker, and remove it cleanly when the phase ends.
- `dashboard_meter_animation_preserves_layout`: shipped dashboard with violet
  glass, 1920×1080 scene canvas, CPU 20→80 and thirty history samples 20→80;
  stable memory/disk/temperature values, 21 frames after the update paint.
  Before: 21–21 frames with layout sync/write; after: 0–0. The gate verifies
  fixed meter/history heights and bottom transform origin, and applies reduced
  motion through the settings API to check the final quantized scales.

**Validation.** Invalidation and disclosure suites, glass integration, targeted
regressions and rustfmt for touched Rust files. No live-compositor or GPU-worker
timing measured.

## 2026-10-24 — spectrum transforms, selective popup fallback and live GPU proof

Area: glass dashboard Player, frontend binding patches, child-lifecycle service
fallback and the live replay harness.

The 24 spectrum bars now retain 44 px layout boxes and set bottom-anchored
`scaleY` directly from each sample, preserving their quantized 4 px minimum.
There is no queued height transition. Conversion alone still performed layout
on every sample: the Player's unchanged seek slider was rebound from its
annotation-canonicalized `0` to the equivalent JSON numeric spelling `0.0`.
Binding patches now compare numeric slider values numerically before writing;
text inputs retain their text semantics. The frontend regression covers an
equivalent numeric spelling and a real changed value.

A shape-stable service fallback can now reuse unaffected authored branches
while a child enters/exits. Prior lifecycle markers are stripped before reused
branches reach rebuild finalization, which captures authored classes and
reapplies the current markers. Root lifecycle, expression recovery, dynamic
structure and conservative retained synchronization guards remain.
`selective_service_fallback_preserves_child_lifecycle` forces a coverage miss on
every service update and compares pixels, text, lifecycle opacity/classes and
marker cleanup against forced full builds.

**Structural A/B, three runs each.** Test profile (unoptimized + debuginfo;
operation counts, not wall-time claims):

- `dashboard_spectrum_updates_preserve_layout`: shipped dashboard, 1920×1080
  scene canvas, 32 source values / 24 visible spectrum bars, 21 alternating
  0.2/0.8 audio updates. Before: 21–21 layout frames; after: 0–0. The gate also
  verifies fixed 44 px geometry, bottom origin and the final quantized scale.
- `selective_service_fallback_preserves_child_lifecycle`: 640×160 raster,
  128 static siblings and a popup, three updates per enter/exit phase. Before:
  0–0 authored nodes reused across six updates; after: 786–786 (131 per update),
  with full-build pixel and lifecycle parity. This narrows authored evaluation;
  fallback finalization/retained reconciliation remains conservative.

**Live GPU validation.** Release with `gpu`, thin LTO, one codegen unit,
Hyprland eDP-1 2880×1800 at scale 1 / 120 Hz; AMD vendor 0x1002, device 0x15bf,
renderD129 (0xe281), dmabuf format 0x34324241. Three fresh isolated processes:
`profiles/popup-live/1706244`, `1715003`, `1718751` (the summary records the
exact capture paths). Each opens/closes calendar and controls near bar timer
deadlines, observes 2.2 s of idle clock ticks, injects six CPU updates 500 ms
apart, then thirty spectrum updates at 33 ms. Config, IPC and state are private;
layer namespaces use `.mesh-replay`. The focused harness waits for actual
worker completions, captured independently of accepted scene submission.

| Window / target | Render frames per run | Validation frames | Layout frames |
| --- | --- | --- | --- |
| Calendar opening / bar | 158–170 | 0–0 | 5–5 |
| Calendar closing / bar | 22–26 | 0–0 | 4–4 |
| Controls opening / bar | 139–156 | 0–0 | 5–5 |
| Controls closing / bar | 25–26 | 0–0 | 4–4 |
| Idle clock / bar | 2–2 | 0–0 | 2–2 |
| Six CPU updates / dashboard | 231–239 | 0–0 | 6–6 |
| Thirty spectrum updates / dashboard | 30–30 | 0–0 | 0–0 |

There were 461–541 successful GPU worker commits per run, including commits
from both child popups. Raw records and the checked aggregate are in
`profiles/popup-live/summary.json`. These are final-path observations, not a
live A/B latency speedup. The first probe ran outside the Nix shell and fell
back because `libEGL.so` was unavailable; rerunning inside `nix develop`
resolved the runtime library path. The earlier GPU probe after only the module
transform conversion still had 30 spectrum layout frames; the numeric slider
comparison removed those in all final captures.

**Remaining finding.** A ready unchanged parent still advances shared-tree
animation preparation while its child waits for a frame callback: calendar
opening prepared the bar 158–170 times for 40–41 child commits, controls opening
139–156 times for 39–44. Parent paints/commits are separate counts; focus/trigger
feedback and clock changes legitimately paint the bar. Callback-aware shared-tree
preparation is a new backlog item, not a claim of a completely idle parent.

**Validation.** Invalidation (85), glass integration (16), interaction/reflow
(18), frontend attribute tests (12), structural A/B gates and three successful
live GPU replays. Touched Rust files pass rustfmt.

## 2026-10-24 — capture-directory correction

Area: evidence paths for the preceding spectrum/popup/live-GPU entry.

The third final capture directory is `profiles/popup-live/1723245`, replacing
`1718751` in that entry. `profiles/popup-live/summary.json` already contains all
three correct paths. The measurements and validation results are unchanged.

## 2026-10-24 — Align live replay and CPU fixture animation timing

On main after `d4604548` · area: replay gate methodology

The embedded CPU fixture previously slept 16 ms after each paint, stretching
tile dwells by raster time, while live input crossed tiles roughly every 100 ms.
It measured only a warmed second sweep against the live shell's first sweep.
Both now use one absolute-time schedule: ten pinned apps / 150 installed apps,
20 tile crossings over two seconds, six pointer positions per 100 ms dwell,
and the same out-and-back route. Late input samples coalesce to the current
position. CPU sampling uses absolute 16 ms ticks; live paint follows compositor
callbacks. Both warm up, leave and settle before measuring.

**Validated.** Release, GPU-feature shell binary, three fresh live GPU processes
and three fresh forced-CPU processes on the available Wayland compositor. All
six pass the unchanged per-class/per-pass maximum comparison with zero
`live_dock_visit_outliers`. GPU windows contain 217–239 measured frames; CPU
windows contain 154–156. The aligned CPU envelope samples seven overlapping
animation nodes instead of six. The previous single-process capture after
`202fbb9a` recorded 51 outliers; earlier repeated failures are in the October 21
live-attribution entry. No runtime speedup or latency comparison is claimed,
and no D9 budget was changed.

The pure schedule test covers late samples, dwell deadlines, turnaround and end
bounds. Debug GPU-feature shell suite: 1,017 passed / 36 ignored. Raw logs are
under ignored `profiles/backlog-2026-10-24/aligned-*`.

## 2026-10-24 — Fold full-layout projection into geometry write-back

On main after `d89e9b0b` · area: retained full layout

Fresh, structural and full retained passes now use the existing sparse writer
with reuse disabled. It rounds/project rects top-down, aggregates clipped fit
extents bottom-up, records visibility/projection entries, and reports geometry
changes in that traversal. The separate `seed_projection` walk is deleted.
Unknown/changed topology still reports an incomplete geometry delta; retained
sparse passes keep their branch reuse.

**Measured.** Standard release (thin LTO, one codegen unit), CPU 6, unchanged
`d4604548` checkout versus candidate. `full_layout_projection_profile`: a
1,365-node four-way/depth-five tree, percentage-width root, fixed-size box
descendants, no text measurer, retained resize between 1200/1201 × 800, 500
layouts per sample. Three alternating before/after process pairs, three samples
each (nine per side): 448.657–533.846 ms before versus 424.933–526.684 ms after;
medians 458.445 versus 440.602 ms. Timing ranges overlap; the deterministic
result is the removed sweep, not an end-to-end shell speedup claim.

Per resize, `layout_extents` falls from 2,730 to 1,365; `layout_write`,
`layout_fit` and `layout_sync` remain 1,365. Gate
`full_layout_write_records_projection_in_one_visit` requires one extent/fit/write
visit per node and compares geometry with stateless full layout across resizes,
including absolute fit contents, clipped overflow and a hidden subtree.

**Validation.** Elements: 314 passed / eight ignored. GPU-feature shell suite:
1,017 passed / 36 ignored. After avoiding unused fresh-tree change-set entries,
the full-layout/geometry-change regressions and complete elements suite pass
again. Formatting and diff checks pass. The older unpinned exploratory samples
were affected by concurrent compilation and are not used for the timing claim.
Raw final logs: ignored `profiles/backlog-2026-10-24/layout-pinned-*`.

## 2026-10-24 — Preserve blocked GPU scenes and retry export on release

On main after `f6a68c5a` · area: scene worker and Wayland backpressure

A `BuffersBusy` completion now parks the exact immutable frame/commit instead
of producing a failed shell completion and forcing a full repaint. Native
dmabuf release requeues export/copy from the retained raster target. No new
commit, script execution, scene recording or raster is needed. The worker keeps
at most one pending/parked frame per surface; supersession, removal and close
discard stale retries outside its queue lock. Non-transient failures retain the
existing full-replay/fallback contract.

Presentation preserves pending logical damage and surface-object checks, waits
for actual dmabuf availability, and preserves parent-before-popup commit order.
Queued/active jobs retain the two-second worker deadline; parked frames and
completed children awaiting their parent do not consume it. The release-before-
completion case retries immediately rather than relying on another wakeup.

**Measured structural control.** Standard release (thin LTO, one codegen unit),
three fresh required-GPU processes (last two pinned to CPU 6). The existing
32×24 native export/lease fixture holds all three slots, applies an 8×8 colour
patch, observes `BuffersBusy`, releases one lease and retries that same commit.
Normal render attempts increment the test raster counter by 1–1; resumed export
increments it by 0–0. All three runs pass pixel checks against the exported slot,
retain partial damage, and preserve the old-release isolation checks. This is
a native GPU test with test-held leases, not a live compositor-stall capture
or a wall-time speedup claim. Gate:
`scene_worker_preserves_partial_damage_and_owns_compositor_leases`.

**Validated.** Eleven generic worker tests pass, including retry identity/damage,
unrelated-surface progress, fatal-error rejection, stale retry rejection, resource
lifetime, and replacement/removal/close cleanup. Default renderer: 342 passed /
13 ignored. GPU-feature presentation: 115 passed. GPU-feature shell: 1,017 passed /
36 ignored. The GPU renderer suite reports 352 passed / one failed / 19 ignored;
its panel recorded-scene parity failure reproduces identically on the unchanged
`f6a68c5a` checkout (38 of 19,200 pixels, worst channel delta 36). It remains in
the backlog; no tolerance was changed. Raw logs are under ignored
`profiles/backlog-2026-10-24/scene-retry/`.

## 2026-10-26 — P2 producer-directed geometry write-back and exact overflow unions

Baseline `dcd94b5b`; isolated candidate branch `codex/p2-sparse-geometry`.
Reviewed the rejected-experiments table and the 2026-10-24 geometry-delta entry
before implementation. No Taffy fork or private API is used.

**Implementation.** A generational layout arena implements Taffy 0.10.1's public
low-level traits and continues to run its flex/grid/block/leaf algorithms and
cache policy. `set_unrounded_layout` records authoritative before/after layouts,
including clean siblings moved by flex, wrapping or alignment. An epoch-indexed
vector deduplicates writes without clearing a hash table sized for a previous
large update. Cache invalidation stops at an already dirty ancestor, matching
Taffy's policy. Sparse write-back follows producer deltas plus changed input
paths. A changed parent's size alone does not force a child scan: native layout
writes report affected child geometry. Origin, rounding-origin, visibility and
padding changes conservatively propagate the projection to descendants.

Layout fit extents and overflow annotation retain indexed child unions. Point
updates preserve exact shrinking bounds and tied extrema, without reconstructing
old contributions from scroll metrics. Full/structural passes rebuild indexes;
missing paths/history keep the full path. Overflow changes, including clamped
scroll offsets, join the frame dirty set. Large producer change sets use full
write-back, and large overflow dirty sets use full annotation. Dense frames
therefore avoid building sparse branch indexes for most of the tree.

**Structural measurements.** `geometry_patch_visit_profile`, three separate
release processes per side, four alternating updates per fixture, 16 and 1,024
siblings, CPU raster at 320×100. For 1,024 siblings, width/text/last-height
patches each measure **1,027–1,027 → 4–4 layout-write visits**, and
**1,032–1,032 → 10–10 annotation visits**. A first-child height change that
moves almost every sibling keeps **1,027** write visits; annotation falls from
2,055 to 1,030 through the dense full pass. The small changing column beside a
large clean column measures 8 → 6 layout-write visits and 15 → 14 annotation
visits. Fit/extents work was already bounded for sparse width changes.

`geometry_patch_frames_scale_with_the_change` additionally proves constant
write-back and annotation visits with every sibling visible (320×1100), on both
growth and shrink frames, with full-tree/retained/pixel parity. Bounds-index
operations grow logarithmically: 21 → 33 for a 16 → 1,024-sibling box-width
patch. Producer work is explicitly counted rather than hidden: that 1,024-item
candidate frame still records **1,027 unrounded writes and 9,239 producer
operations** (child traversal, layout dispatch and invalidation). This removes
redundant downstream scans; it does not make Taffy's flex algorithm sparse.

**Release timings.** Same thin-LTO, one-codegen-unit GPU-feature shell test
profile on both sides; explicit CPU `PixelBuffer` raster. Three alternating
baseline/candidate pairs, 200 updates per sample after three initialization
paints, ordinary unpinned desktop in use, no concurrent compilation. Rows below
are the range of per-run **paint p50 in milliseconds**. Paint includes bindings,
style/layout, retained updates and raster; handler sync is measured separately
in the raw data and is excluded here. The first four cases keep all siblings
visible at 320×1100; `box_height_first` uses the 320×100 clipped workload.

| Case | Siblings | Baseline paint p50, ms | Candidate paint p50, ms |
| --- | ---: | ---: | ---: |
| `clean_column` | 16 | 0.137–0.139 | 0.147–0.150 |
| `clean_column` | 1,024 | 0.236–0.236 | 0.233–0.235 |
| `box_width` | 16 | 0.144–0.145 | 0.141–0.144 |
| `box_width` | 1,024 | 1.417–1.515 | 1.275–1.332 |
| `text_width` | 16 | 0.216–0.217 | 0.208–0.215 |
| `text_width` | 1,024 | 2.122–2.295 | 1.900–1.992 |
| `box_height_last` | 16 | 0.142–0.145 | 0.145–0.146 |
| `box_height_last` | 1,024 | 1.444–1.623 | 1.257–1.292 |
| `box_height_first` | 16 | 0.220–0.223 | 0.224–0.230 |
| `box_height_first` | 1,024 | 9.648–12.037 | 9.679–10.140 |

Sparse 1,024-sibling cases improve; the already scoped clean-column workload is
largely unchanged. Small workloads can pay additional bookkeeping: notably
clean-column/16 adds about 0.01 ms. Dense-case ranges overlap; no dense-frame
speedup or live glass/GPU latency claim is made. An initial always-sparse
implementation measured 12.717–12.951 ms versus 12.425–12.527 ms on the dense
1,024-sibling case. The final candidate uses the full path for large change
sets instead; the initial data and executable are retained under
`/tmp/mesh-p2-evidence/initial-sparse/`.

**Validation.** Final release GPU-feature shell suite: **1,032 passed,
36 ignored, zero failures**. Elements: **320 passed, 8 ignored**; interaction:
**52 passed**. Native Taffy remains the independent full-layout oracle. The
geometry matrix covers early/middle/last growth and shrink at 16/1,024 siblings,
wrap, flex grow/shrink, alignment, fractional padding/coordinates, hidden nodes,
intrinsic text probes and nested absolute/fixed/promoted descendants. Exact
changed-node reports are checked against full geometry. Overflow tests compare
every metric and offset clamp, including clipping, negative bounds, tied extrema,
missing history and invalid paths. The additional optimized shell pixel matrix
compares layouts, scroll metrics, retained command geometry/clips and every pixel
for wrap/grow/shrink/alignment/fractional/clipped/fixed cases at both sizes and
all three target positions. Existing promoted-popup and lifecycle tests pass.
The structural gate and both visit profiles also pass separately.

**Scope remaining.** Display-list patches under layer/scrollbar/clip/scale/scroll
scopes, and sibling unions for shrinking display coverage, remain the P2 display
backlog item. Compound Lua synchronization remains D1. No public styling or
module contract changed. The completed producer-delta design note is removed;
this record retains its outcome and git retains its design.

**Evidence/reproduction.** `/tmp/mesh-p2-evidence/` contains the baseline and
candidate test executables, `bench.py`, `timings.json`, `visits.json`, all three
per-side visit logs, `candidate-structural-gate.log`, per-case timing logs,
`final-release-tests.log`, and the initial always-sparse trial. Element and
interaction output is `/tmp/mesh-p2-unit-tests.log`. Build:
`nix develop -c cargo test --release -p mesh-core-shell --features gpu --lib`.
Timing gate: `geometry_patch_frame_timing_profile --ignored --nocapture`, with
`MESH_GEOMETRY_CASE` selecting the case and `MESH_GEOMETRY_VISIBLE=1` for the
visible workloads. Separate worktrees and `/tmp/mesh-p2-target` keep the main
checkout and its build artifacts untouched. No live compositor replay was run.

## 2026-10-25 — gate shared-tree popup preparation by affected targets

Base `d02ba382`, isolated branch `codex/handler-popup-glass`. Reviewed the
rejected-experiments table and the preceding parent-scene preservation entry.

Animation-only frontend frames report their affected realized popovers through
retained snapshot paths. The scheduler and render loop wait when all of those
popovers lack a presentation slot, even if the parent is ready. Finished parent
keyframes retained for forwards fill do not widen that target set. Unknown or
parent animation paths, input/script/resource invalidation, initial configure
work and non-popover children keep conservative preparation. A ready child can
still advance while its parent waits for a callback or buffer release.

**Release measurement.** `blocked_popup_animation_preparation_profile`,
GPU-feature shell test binary, optimized with thin LTO; synthetic 120×36 parent
and 72×32 popup, parent ready, popup callback pending, 100 render attempts per
sample. Three interleaved broad-gate / target-gate pairs in one process:
preparation calls **100–100 → 0–0**; elapsed **1.135–1.178 ms → 0.030–0.037 ms**
per 100 attempts. The broad-gate control returns no target restriction and
therefore executes the pre-change readiness path. This fixture measures shell
preparation dispatch, not a real popup's tree/layout cost or GPU frame latency.
The gate asserts the preparation counts rather than a noisy timing ratio.

**Validation.** `cargo test --release -p mesh-core-shell --features gpu --lib --
--test-threads=1`: **1,024 passed, 37 ignored, zero failures**. Regressions cover
callback and buffer backpressure, input/script fallback, resumption, the inverse
ready-child/blocked-parent case, missing paths and completed parent keyframes.
The ignored release preparation benchmark also passes. Source and measurement
artifacts are isolated from the main checkout; scratch evidence is under
`/tmp/mesh-popup-glass/` (`shell-tests.log`, `popup-benchmark.log`).

## 2026-10-25 — live glass first open after popup readiness gating

Measured `e012da95`, normal **release** GPU build (thin LTO), separate branch
`codex/handler-popup-glass`; no additional runtime change in this measurement.
Binary SHA-256:
`e721e06a0fc84caee934df95969d5c868befa25676740d9f5eb8e3c25e1fb86e`.

**Environment and workload.** Main Hyprland 0.56.2 compositor, `wayland-1`,
2880×1800 at scale 1 / 120 Hz, AMD render node `renderD129` (PCI 1002:15bf).
The runtime reports GPU device `0xe281`, dmabuf format `0x34324241`, modifier
`0xffffffffffffff`; no CPU fallback or protocol error in the selected runs.
The desktop remains in normal use, with the existing quickshell shell present;
these are not pinned or otherwise isolated idle-machine latency guarantees.
The launcher indexes 68 listed desktop entries and requests a 596×512 popup;
the wallpaper directory contains five images. Shared OS/image caches are warm;
"first" means first show in a fresh MESH process, not cold disk caches.

A private copy of config/settings/profile/state and a private IPC socket keep
all profile changes out of the checkout and the user's saved configuration.
The hand-built test profile copies the shipped glass composition's roots and
resources and explicitly adds `@mesh/glass-wallpapers`: the current shipped
composition selects the newer `@mesh/wallpaper-carousel`, while this backlog
item follows the original picker investigated on 2026-10-24. Hidden-layer
prewarming is enabled and finishes before the selected first opens.

**Method.** Three fresh processes (scratch captures **2, 6, 8**), four opens of
each target per process. Picker: `shell:show_surface:@mesh/glass-wallpapers`
over its private IPC socket, followed by hide between opens. Launcher: actual
Wayland virtual-pointer clicks on its dock trigger, followed by an outside
click to dismiss; no synthetic application launch or template-state injection.
Stage profiling and `WAYLAND_DEBUG=1` are enabled throughout. Picker time starts
immediately before the IPC send; launcher time starts at the logged native
pointer press. The endpoint is the first non-null `wl_buffer` attachment and
following `wl_surface.commit` for that target, correlated through its layer role
or `get_xdg_surface` / `get_popup` requests. Protocol lines are timestamped on
receipt by the local collector, so small pipe/collector overhead is included.
This includes asynchronous GPU scene completion up to buffer commit, but is
not compositor presentation feedback or a measurement of physical scanout.

| Target | First open, 3 fresh processes | Later opens, 9 samples |
| --- | ---: | ---: |
| Original glass wallpaper picker | **42.541–45.403 ms** | **9.980–17.861 ms** |
| Dock launcher | **304.658–490.097 ms** | **42.209–66.410 ms** |

A separate build overlapped trial captures 3, 4 and 7; those samples are
excluded from the table. Compiler absence was checked after capture 2; captures
6 and 8 additionally sampled `rustc` activity every 0.5 s and recorded zero
processes throughout. Trial 1 used Escape for dismissal, which did not reliably
close the launcher; trial 5 was stopped by another shell runner's SIGTERM.
Both trials are excluded. Later probes use a distinct executable process name
and outside-click dismissal. No competing process was stopped for this work.

**Finding.** The first launcher child `total_surface_render` records are
322.453, 259.051 and 444.790 ms in the three selected runs, accounting for most
of the first-open delay. That synchronous timer covers canvas allocation,
backdrop preparation, child display-list/scene recording and present submission.
It does not establish which of those operations is responsible, so no shader,
font or icon attribution is claimed. The backlog now asks for that attribution;
the live-measurement item itself is complete. This is a current-behavior
measurement, not an A/B speedup claim for the preceding popup gate.

**Evidence and reproduction.** `/tmp/mesh-popup-glass/` retains `capture.py`,
`analyze.py`, the private `config/`, `monitors.json`, `workload.json`,
`run-{2,6,8}.log` / `.jsonl`, `marks-{2,6,8}.json`, `load-{6,8}.json` and
`results.json`. The collector runs inside `nix develop` with `MESH_BACKEND`,
`MESH_MODULE_GRAPH_PATH`, `MESH_SETTINGS_PATH`, `MESH_HOME`, `XDG_STATE_HOME` and
`MESH_IPC_SOCKET` explicitly scoped to the probe. The picker uses ordinary IPC;
the launcher uses `wlrctl pointer move/click`. The probes shut down after each
run. The popup implementation's release suite remains 1,024 passed / 37 ignored;
this commit changes only the backlog, status and this measurement record.

## 2026-10-26 — retain display commands beneath compositing and scroll scopes

Baseline `8adb3e02`; isolated candidate branch `codex/p2-display-scopes`.
Reviewed the rejected-experiments table and the preceding P2 geometry record.
This completes the display-scope fallback item; shrinking display coverage and
retained span-array copying remain separate backlog work.

**Implementation.** The sparse command index retains all of an owner's local
command positions, including trailing scrollbars and layer/scroll push/pop
commands. Topology-stable updates replace persistent command leaves along dirty
paths. Changed child bounds repair compositing and filter clips without
rebuilding clean paint payloads or child command topology. Filter replay regions
are refreshed, and old/new effect coverage is included in damage. Scope-owned
span coverage is repaired along with ordinary spans. Ordered spans use indexed
lookups; trailing scrollbar spans retain conservative span-array repair.

Path resolution carries live cumulative affine coordinates and retained scroll
content spaces. Entry bounds inside retained content stay anchored to its
viewport, and only viewports on updated paths receive sparse damage. A moved
viewport invalidates sparse entry collection. Stable overflow metrics update an
existing scrollbar owner, and retained offset-only frames replace the owner's
node and scroll commands without visiting content. Non-retained offset changes,
changes to descendant clip/transform spaces, visibility/topology changes and
missing history retain the conservative path. Scroll-content eligibility changes
from paint material/primitive updates also keep full entry collection.

**A/B method.** Normal release profile (thin LTO, one codegen unit), renderer
unit-test executables, same fixture source on both sides. The baseline worktree
adds only `scoped_display_patch_profile`; it does not change runtime code. Three
alternating baseline/candidate process pairs; each process contains three
alternating rounds per workload, each with 100 updates after three initialization
updates. There are nine p50 samples per side and row below. The ordinary desktop
is unpinned and remains in use. The harness checks that no `rustc` process is
active before each executable; all shell compilation/tests finished first.

The fixture has 16 or 1,024 box siblings in a 320×1100 surface, one width toggled
20↔40 px, and wider clean siblings that keep the child union's extrema stable.
This isolates command preparation from the separate shrinking-union problem.
Scopes are overflow clip, 0.95 scale, 0.7 opacity, 2 px foreground filter blur,
retained hidden-overflow scroll, or retained scroll with scrollbars. Scroll
metrics are explicit (100 px range, 5.5 px offset). The measured interval is
`RetainedDisplayList::update_with_dirty_nodes`, excluding retained-object dirty
classification, layout, handler synchronization and raster. These are display
preparation timings, not whole-frame, live GPU or first-open latency results.
The ignored harness also records a deliberately forced conservative control;
the table uses only actual baseline/candidate rows (`control == false`).

| Scope | Siblings | Baseline preparation p50, ms | Candidate preparation p50, ms |
| --- | ---: | ---: | ---: |
| `clip` | 16 | 0.004749–0.004749 | 0.004749–0.004749 |
| `clip` | 1,024 | 0.009498–0.009498 | 0.010685–0.010685 |
| `scale` | 16 | 0.004749–0.004749 | 0.004749–0.005936 |
| `scale` | 1,024 | 0.009498–0.009498 | 0.010685–0.011872 |
| `opacity` | 16 | 0.010685–0.010685 | 0.004749–0.005936 |
| `opacity` | 1,024 | 0.349048–0.390602 | 0.008310–0.008311 |
| `filter` | 16 | 0.010685–0.011872 | 0.005936–0.005936 |
| `filter` | 1,024 | 0.350235–0.381104 | 0.008310–0.008311 |
| `scroll` | 16 | 0.017808–0.017809 | 0.004749–0.004749 |
| `scroll` | 1,024 | 0.960476–0.981846 | 0.008310–0.008311 |
| `scrollbar` | 16 | 0.017808–0.017809 | 0.004749–0.005936 |
| `scrollbar` | 1,024 | 0.964037–0.987782 | 0.008310–0.008311 |

At 1,024 siblings, opacity/filter display-build visits are **1,026 → 1**;
scroll/scrollbar visits are **1,025 → 1**, with display-entry visits
**1,025 → 0**. All nine samples agree. Clip/scale were already sparse on the
baseline: build visits stay one and entry visits zero. They pay about 1–2.4 µs
more preparation in the large fixture; no speedup is claimed for those cases.
Timer quantization is visible at this scale. The principal win is removal of
layer and scroll fallbacks, not a universal latency improvement.

An initial repair implementation scanned every retained span to look up changed
owners. It passed parity but regressed the already-sparse large clip/scale cases
from about 0.0095–0.0107 ms to 0.0214 ms. It was replaced by indexed lookups on
ordered spans, leaving the final ranges above. Initial executable, raw output
and JSON remain in `/tmp/mesh-display-evidence/initial-span-scan/`.

**Validation.** Final renderer debug suite: **342 passed, 14 ignored**; final
renderer release suite: **341 passed, 14 ignored**. Final release GPU-feature
shell suite: **1,034 passed, 37 ignored**. Zero failures. The expanded
`geometry_command_patches_skip_siblings_and_match_full_build` gate covers
16/1,024 siblings, first/middle/last targets, growth and shrink, clip/scale,
opacity/filter layers, scroll and scrollbar ancestors. It also changes layer
owner geometry or scroll-owner overflow metrics with a leaf. Build visits stay
one for a single dirty node and two for the paired changes. Commands, entries,
subtree coverage, replay spans, layer/filter metadata, fresh full raster and
partial repaint pixels match the full oracle. Partial repaints use the shipped
blur-damage expansion. The retained-offset test additionally asserts one build
visit and immutable content-command reuse. Existing scroll shift/damage,
promoted-popup, animation and lifecycle tests pass. Formatting and diff checks
pass. No live compositor replay was run or claimed.

**Limits and remaining scope.** A scope change that actually changes descendant
coordinate spaces still rebuilds those descendants. A child giving up an edge of
an ordinary ancestor's bounds still triggers a sibling union scan. Persistent
commands reuse clean branches, but flat retained span arrays can still copy
unrelated entries; scrollbar-containing span repair still scans those arrays.
Neither those costs nor the independent P3/D1 table-write observation question
is presented as completed.

**Evidence/reproduction.** `/tmp/mesh-display-evidence/` retains both profile
executables, `bench.py`, `timings.json` (432 rows including the auxiliary
controls), six raw process logs and the printed summary. Run
`cargo test --release -p mesh-core-render --lib scoped_display_patch_profile --
--ignored --nocapture --test-threads=1` inside `nix develop`. Renderer suite logs
are `/tmp/mesh-display-final-debug.log` and
`/tmp/mesh-display-final-release-render.log`; the final shell log is
`/tmp/mesh-display-final-shell.log`. Builds use `/tmp/mesh-p2-target`, leaving
main-checkout build artifacts and the user's profile edits untouched. Temporary
implementation and baseline worktrees are removed after committing/integration.

## 2026-10-26 — indexed shrinking display coverage

Baseline `4005afb4`. The prior display-scope command work was already complete;
this change finishes the separate sibling-union scan item. Retained span-array
copying and scrollbar span repair remain in the backlog. Reviewed the rejected
experiments before implementation.

**Implementation.** Each built paint subtree retains a balanced child-coverage
index keyed by direct-child NodeId. Sparse updates replace only the changed
leaf and its ancestor index branches, preserving prior retained snapshots and
sharing clean branches. Inner-to-outer repair updates exact child unions even
when a child gives up an extremum; no live sibling walk or preclip recheck is
needed. A parent whose coverage is unchanged stops bounds propagation. Full or
structural rebuilds reconstruct the index from built children; omitted children
remain omitted. Layer/filter clips still repair from these exact bounds, and
retained scroll content still propagates its anchored viewport.

**A/B method.** Normal release profile (thin LTO, one codegen unit), built in
`nix develop` with `CARGO_BUILD_JOBS=4` and `/tmp/mesh-p2-target`. The saved
baseline executable adds only the ignored shrink-profile fixture, with no
runtime changes. Three alternating baseline/candidate pairs, pinned to CPU 2,
with no active rustc process during timing. Each executable runs three rounds
of 100 measured updates after three initialization updates, with an additional
conservative material-dirty control. The table excludes that control and gives
ranges across nine per-round p50 samples on each side.

The fixture has 16 or 1,024 direct box children in a 320×1100 surface. Clean
children are 80×1 px; the middle child alternates 160↔120 px width, uniquely
defining the child union's right edge. Half the measured updates therefore
shrink that union. Scopes are plain, clip, 0.95 scale, 0.7 opacity, 2 px foreground
blur, retained hidden-overflow scroll, and retained scroll with scrollbars.
Explicit scroll metrics have a 100 px range and 5.5 px offset. Timings cover
`update_with_dirty_nodes` only, excluding dirty classification, layout and raster.
Timer quantization is visible; these are preparation timings, not live frame
or launcher first-open results.

| Scope | Siblings | Baseline preparation p50, ms | Candidate preparation p50, ms |
| --- | ---: | ---: | ---: |
| `plain` | 16 | 0.004749–0.008311 | 0.004750–0.005936 |
| `plain` | 1,024 | 0.040368–0.043931 | 0.010686–0.016622 |
| `clip` | 16 | 0.004749–0.005937 | 0.004749–0.005936 |
| `clip` | 1,024 | 0.041555–0.047492 | 0.010686–0.011873 |
| `scale` | 16 | 0.004749–0.007123 | 0.004749–0.005936 |
| `scale` | 1,024 | 0.041555–0.045118 | 0.010686–0.013061 |
| `opacity` | 16 | 0.005936–0.007124 | 0.005936–0.007124 |
| `opacity` | 1,024 | 0.039181–0.043930 | 0.008311–0.009499 |
| `filter` | 16 | 0.005936–0.005937 | 0.004750–0.005936 |
| `filter` | 1,024 | 0.039181–0.040369 | 0.008311–0.009499 |
| `scroll` | 16 | 0.004750–0.005936 | 0.004749–0.007123 |
| `scroll` | 1,024 | 0.007124–0.008311 | 0.008311–0.009498 |
| `scrollbar` | 16 | 0.004750–0.005936 | 0.004749–0.005936 |
| `scrollbar` | 1,024 | 0.008311–0.009498 | 0.008311–0.009499 |

For plain/clip/scale/opacity/filter shrink updates, ancestor visits are
**18 → 2** at 16 siblings and **1,026 → 2** at 1,024 siblings; display-build
visits remain **1** and display-entry visits **0**. Bounds-index visits are
**5 / 11**, respectively: logarithmic branch repair rather than a sibling scan.
Retained scroll already bounded ancestor visits at two; its index bookkeeping
adds roughly 1–2 µs in the large fixture, with no scroll speedup claimed.
Flat span copying remains visible in the large ordinary cases.

**Validation.** The existing
`geometry_command_patches_skip_siblings_and_match_full_build` performance gate
(already run by `tools/check-performance`) now requires exactly three ancestor
visits at both 16 and 1,024 siblings for every tested scope and update, including
shrinks. It also bounds index visits logarithmically. First/middle/last growth
and shrink compare complete commands, entries, subtree bounds, replay spans,
layer/filter metadata, full raster and partial-repaint pixels against full
rebuilds. The index regression covers tied extrema, empty bounds, nonmonotonic
IDs, all-axis growth/shrink and immutable prior snapshots at 1/3/16/1,024 leaves.
Release baseline renderer suite: 341 passed, zero failures; candidate: 342
passed, zero failures. Release GPU-feature shell suite: **1,034 passed**,
37 ignored, zero failures. Formatting and diff checks pass.

**Evidence/reproduction.** `/tmp/mesh-coverage-evidence/` contains saved baseline
and candidate executables, `bench.py`, `timings.json`, six raw benchmark process
logs, the summary and build/test logs. Run
`cargo test --release -p mesh-core-render --lib shrinking_display_coverage_profile -- --ignored --nocapture --test-threads=1`
inside `nix develop`. No live compositor or hardware replay is claimed.

## 2026-10-26 — persistent replay spans and indexed scrollbar repairs

Baseline `0d2943a0`. This completes the P2 retained span-array item; P3/D1 stays
deferred pending runtime write observation. Reviewed the rejected-experiments
table and the previous display-scope and shrinking-coverage records first.

**Implementation.** Retained subtrees and frame plans now share a persistent
`PaintSpanSequence`. Leaves contain at most 16 spans; branches contain at most
16 child links. Links retain command offsets, so rebuilding an ancestor reuses
clean child span storage without shifting/copying every descendant entry.
Construction moves child links into the balanced tree without redundant Arc
increments. Leading spans, child branches and trailing scrollbar spans are in
command order. Sparse coverage repair uses retained command positions to look
up exact owner ranges, including trailing scrollbars, and copies only touched
leaves and branch metadata. Diagnostic `as_slice()` materializes only on demand;
preparation and replay use branch storage.

The parity gate exposed stale published metadata: sparse updates repaired the
retained spans but left the frame plan's replay spans at the prior generation.
The sparse publication path now shares the repaired sequence and refreshes
changed filter-layer regions. The full publication path also shares spans
instead of converting the complete retained span array. Commands, damage and
published replay metadata now advance together.

**A/B method.** Normal release profile (thin LTO, one codegen unit), builds/tests
inside `nix develop`, `CARGO_BUILD_JOBS=4`, `/tmp/mesh-p2-target`. The saved baseline
adds only `retained_display_span_profile` and its timing output to the unchanged
runtime. Three alternating baseline/candidate process pairs pinned to CPU 2;
no rustc process is active during timings. Each process runs three rounds of
100 measured updates after three initialization updates. Ranges below cover
nine round samples per side. The desktop remains active; timer quantization
and run-to-run noise are visible in microsecond samples.

Fixture: 16 or 1,024 direct box children in a 320×1100 surface. Clean children
are 80×1 px; the middle child alternates 160↔120 px width. Scopes are plain,
retained scroll with scrollbars, and an unretained scroll owner with 0.95 scale
and scrollbars. Explicit scroll metrics have a 100 px range and 5.5 px offset.
The timed interval is `update_with_dirty_nodes`, excluding dirty classification,
layout, replay selection and raster. These are display preparation timings,
not whole-frame, live GPU or launcher latency results.

| Scope | Siblings | Baseline mean, ms | Candidate mean, ms | Baseline p50, ms | Candidate p50, ms | Baseline p90, ms | Candidate p90, ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `plain` | 16 | 0.004797–0.005165 | 0.005189–0.007943 | 0.004749–0.004749 | 0.004749–0.008311 | 0.005936–0.005937 | 0.005937–0.008311 |
| `plain` | 1,024 | 0.011291–0.014722 | 0.009035–0.010508 | 0.010686–0.013060 | 0.008311–0.009499 | 0.011873–0.022559 | 0.009499–0.018996 |
| `scrollbar` | 16 | 0.005390–0.006851 | 0.005224–0.006589 | 0.004750–0.007124 | 0.004749–0.005936 | 0.005937–0.007124 | 0.005937–0.008311 |
| `scrollbar` | 1,024 | 0.008857–0.010104 | 0.008762–0.011766 | 0.008311–0.009498 | 0.008311–0.010686 | 0.009498–0.013060 | 0.009499–0.018996 |
| `unretained-scrollbar` | 16 | 0.004975–0.007088 | 0.005272–0.007622 | 0.004749–0.004750 | 0.004749–0.007124 | 0.005936–0.014247 | 0.005937–0.015435 |
| `unretained-scrollbar` | 1,024 | 0.013262–0.018142 | 0.009617–0.013559 | 0.011873–0.015435 | 0.009498–0.013060 | 0.015435–0.024933 | 0.010686–0.020184 |

The measured plain and unretained-scrollbar sparse frames copy exactly **2 span
entries** at both sizes; retained scroll copies **1**. Lookup visits are **4 / 5**
for plain, **3 / 5** for unretained scrollbars, and **2 / 2** for retained scroll.
Build visits remain one and entry visits zero. The baseline has no new span
counters; its full retained array copy and scrollbar scan are identified by the
old code, rather than presented as instrumented baseline counts. No speedup is
claimed for retained-scroll sparse updates or the small fixtures.

**Conservative controls and limits.** The harness also forces the existing
conservative path with a material-dirty summary, leaving live trees and dirty
IDs identical. Those updates still rebuild commands and traverse child lists;
this change does not claim proportionality for that path.

| Scope | Siblings | Baseline conservative p50, ms | Candidate conservative p50, ms |
| --- | ---: | ---: | ---: |
| `plain` | 16 | 0.010686–0.014248 | 0.010686–0.016623 |
| `plain` | 1,024 | 0.479668–0.560405 | 0.478481–0.522411 |
| `scrollbar` | 16 | 0.018997–0.028495 | 0.018997–0.020184 |
| `scrollbar` | 1,024 | 1.146931–1.485310 | 1.127934–1.355896 |
| `unretained-scrollbar` | 16 | 0.009499–0.010686 | 0.010685–0.014248 |
| `unretained-scrollbar` | 1,024 | 0.478482–0.544970 | 0.506977–0.593649 |

Large plain and retained-scroll control ranges overlap. Unretained-scrollbar
controls remain slower in some runs (paired process median p50 changes: about
+9%, +16%, then unchanged); no universal preparation improvement is claimed.
The metadata allocation/reference-count tradeoff remains visible on this
conservative workload. Replay selection still scans replay spans;
opaque retained-scroll replay remains a separate backlog item.

**Measured iterations.** A binary branch tree passed parity but made conservative
rebuild controls slower: the large plain p50 range was 0.529536–0.752749 ms vs
0.490356–0.530723 ms baseline. Switching to 16-way branches removed most branch
allocations; moving child links rather than cloning their references then
brought the plain control into the final overlapping ranges above. Raw sample
JSON, summaries and executables for both intermediate candidates are retained
under `binary-branches/` and `multiway-initial/` in the evidence directory.
The initial flat chunking approach was replaced before benchmarking so ancestor
rebuilds could share clean spans too.

**Validation.** Release baseline renderer: **342 passed**, 16 ignored, zero
failures; final renderer: **343 passed**, 16 ignored, zero failures. The expanded
`geometry_command_patches_skip_siblings_and_match_full_build` gate covers
16/1,024 siblings, first/middle/last growth, shrink and repeated moves, plain,
clip, scale, opacity/filter layers, retained scroll/scrollbar and unretained
scrollbar scopes. It compares commands, entries, subtree bounds, replay spans,
published frame spans/filter regions, full raster and partial-repaint pixels
against full rebuilds. It requires bounded span-copy/lookup work, ordered spans,
shared publication storage and immutable old snapshots. The new
`offset_span_branches_preserve_snapshots_and_bound_repairs` gate requires exactly
one copied leaf entry at both sizes, logarithmic lookup visits, correct nested
offsets and distinct leading/trailing owner spans; it is in
`tools/check-performance` alongside the existing geometry gate.
Release GPU-feature shell suite: **1,034 passed**, 37 ignored, zero failures.
Formatting, shell-script syntax and diff checks pass.

**Evidence/reproduction.** `/tmp/mesh-span-evidence/` contains baseline/candidate
executables, `bench.py`, `timings.json` (216 rows including controls), six process
logs, summary and build/test logs. Run
`cargo test --release -p mesh-core-render --lib retained_display_span_profile -- --ignored --nocapture --test-threads=1`
inside `nix develop`. No live compositor or hardware replay is claimed.

## 2026-10-26 — launcher first-open attribution: cold XDG icon lookup

Baseline `9122f5e3` plus profiling-only child preparation probes. This completes
attribution of the earlier 305–490 ms live launcher delay; the identified
optimization is a separate backlog item. No speedup is claimed in this entry.

**Finding.** The first child paint spends about **95–98%** of its synchronous
preparation in icon commands. Both CPU and GPU paths take roughly **250–269 ms**
there; later first-frame icon work is **0.135–0.395 ms**. The narrow icon raster
counter accounts for only **1.298–3.627 ms** in cold samples. Canvas creation,
backdrop context and display-list construction do not explain the long first
open. Resource lookup inside icon commands is the dominant cold path.

A separate CPU stack capture, correlated to the cold child's replay interval,
contains **24 of 29 UI-thread user-CPU samples** under
`mesh_core_icon::xdg::find_icon_in_theme_with_catalog` / named-icon resolution.
Twenty include `icon::theme::Theme::find_icon_here`; thirteen include filesystem
metadata calls, and two include theme-index parsing/search construction. These
are inclusive overlapping sample counts, not additive wall-time percentages.
`statx` is the most frequent leaf frame (11 samples). Kernel/off-CPU time is not
represented by those user-only samples.

The code explains why the async file-raster work did not remove this stall:
`resolve_icon_for_render` first calls `resolve_icon_for_module` synchronously.
An uncached semantic lookup reaches `find_icon_in_theme_with_catalog`, which
constructs `IconSearch::new_from(...).search().icons()` and searches the theme
filesystem before returning a target. The render-time async resolution queue
is only reached after that immediate lookup returns `Missing`. Per-query caches
make reopens cheap but do not prepare previously unseen names/sizes before the
first child frame. Moving cold semantic/XDG resolution off paint, or publishing
a prepared theme index/targets, must preserve icon fallback correctness and
consumer repaint subscriptions; no behavior change is implemented here.

**Environment and method.** Normal release CLI build, default GPU feature,
thin LTO / one codegen unit, `CARGO_BUILD_JOBS=4`, built in `nix develop`.
Binary SHA-256: `960960da0358fa9382b31df07c9a8cee9faba18c50a16e16a9fa84c5ef1cc321`.
Main Hyprland `wayland-1`, 2880×1800 at scale 1 / 120 Hz, AMD device `0xe281`,
dmabuf format `0x34324241`, modifier `0xffffffffffffff`. The desktop remains
active with quickshell present. No rustc process is observed in any selected
capture (sampled every 0.5 seconds); runs are not CPU-pinned.

A private copy of the historical glass profile/settings/module graph preserves
the earlier fixture's roots, icon/font preferences and wallpaper. Its module
path points to the current checkout. Config, home, state and IPC socket paths
are private to the probe; checkout preferences are not changed. Hidden-layer
prewarming is left enabled and boot settles for six seconds before profiling
is enabled. OS caches are shared/warm; "first" means first open in a fresh
process. Each launcher popup requests 596×512 logical pixels. Its first replay
has 42 primitive, 17 text, 17 icon, one control and one scrollbar command.

Three alternating CPU/GPU process pairs use the same executable with
`MESH_RENDER_GPU=0` or `1`. Runtime logs confirm CPU/SHM or the real GPU path,
with no GPU fallback. Each process gets four native Wayland virtual-pointer
clicks on the launcher trigger, with an outside click and 0.8 s dismissal wait
between opens. The endpoint is the first non-null buffer attachment followed
by `wl_surface.commit` for that newly created popup; the start is the logged
native pointer press. This includes asynchronous GPU completion up to buffer
commit, not compositor presentation feedback/physical scanout. A local pipe
collector timestamps protocol receipts, adding small collector/pipe overhead.

| Target/mode | First open, 3 processes | Later opens, 9 samples |
| --- | ---: | ---: |
| CPU/SHM, profiling enabled | 356.355–384.859 ms | 56.658–86.966 ms |
| GPU, profiling enabled | 311.699–345.658 ms | 35.688–85.145 ms |

**First child preparation breakdown** (three samples per mode; nested rows must
not be added to their parent):

| Operation | CPU, ms | GPU, ms |
| --- | ---: | ---: |
| Total synchronous child preparation | 262.351–273.701 | 259.120–277.844 |
| Canvas setup | 0.823–1.036 | 0.001–0.002 |
| Backdrop context | 0.002–0.003 | 0.002–0.003 |
| Component child paint | 261.172–272.305 | 258.859–277.566 |
| Root snapshot | 0.013–0.024 | 0.009–0.023 |
| Display list | 1.822–2.375 | 1.777–3.358 |
| Command selection | 0.002–0.002 | 0.002–0.007 |
| Canvas session | 0.001–0.002 | 0.001–0.001 |
| Command replay/recording | 259.279–269.848 | 257.020–274.109 |
| Icon commands (subset) | 249.975–259.866 | 252.703–268.947 |
| Text commands (subset) | 3.232–4.287 | 3.378–3.946 |
| Icon raster counter (subset) | 1.298–3.627 | 1.484–2.850 |
| Canvas finalization | 0.004–0.005 | 0.002–0.002 |
| Damage/blur metadata | 0.014–0.018 | 0.014–0.015 |

The first child timer can describe a preparation attempt before its first
successful buffer commit; the commit latency above is the user-visible
pipeline endpoint. Input handling, parent preparation, configure callbacks and
GPU completion account for the remainder outside this child timer. This entry
does not attribute that smaller remainder to one cause.

**Instrumentation check.** Repeated native-click captures with built-in
profiling disabled still reproduce the stall: CPU first open **314.704–340.105
ms** (2 fresh processes), GPU **307.211–361.935 ms** (3 fresh processes). Later
opens are **65.685–99.011 ms** (6 CPU samples) and **38.518–72.827 ms** (9 GPU
samples). These are separate runs, not paired instrumentation-overhead or
speedup estimates. A CPU control whose popup was already created before the
marked click is excluded. The separate stack capture is also excluded from
latency ranges; it samples the actual cold child replay window. The startup
pilot with invalid module-path syntax is not a measurement.

**Observability and validation.** Profiling-enabled runtime samples now split
child canvas setup, backdrop context, component paint and damage/blur work.
Child paint logs split snapshot/display-list/selection/session/replay/finalize,
plus command classes and nested text/raster counters. All timing/attribution
collection is gated by built-in profiling; normal painting keeps that work off.
The profiler guide documents the nested scopes and commit boundary. Live CPU
and GPU runs complete all four opens and orderly shutdown. Release GPU-feature
shell suite: **1,034 passed**, 37 ignored, zero failures. Formatting and diff
checks pass on the changed files. No renderer, scheduling or icon-resolution behavior is fixed
or benchmarked as an optimization in this commit.

**Evidence/reproduction.** Ignored `profiles/launcher-attribution/` contains
`capture.py`, `profile_extra.py`, `analyze.py`, `analyze_stacks.py`, private
config/state, instrumented and pre-probe binaries, metadata, `results.json`,
`unprofiled-results.json`, 12 process logs/JSONL files plus marks/load records,
the pilot, stack capture, raw `first-open.perf.data`, symbolized `stacks.txt`,
`stack-summary.json`, build/test logs and summaries. Native pointer injection
uses `wlrctl`; stack sampling uses `perf record -e cpu-clock -F 499 -k
CLOCK_REALTIME --call-graph dwarf -p <probe-pid>`. The source inspection points
are `render/child.rs`, `shell_component/mod.rs`, `surface/icon.rs`,
`ui/icon/src/registry.rs`, and `ui/icon/src/xdg.rs`.

## 2026-10-26 — launcher cold icon lookup leaves the paint thread

**Change.** Named-icon painting checks cached targets and prepared bindings
without filesystem access or waiting for the live registry mutex. Cold host
lookups run on bounded resource workers with shared immutable binding/catalog
snapshots; publication checks registry generation and resource revision. Pending
icons stay blank until their target or terminal missing fallback is ready, then
wake their subscribed consumers. Unprepared higher-priority candidates retain
precedence. XDG cache keys include captured catalog roots. Prepared font result
entries charge shared-target metadata rather than the entire font per glyph.
Synchronous APIs and the no-worker/no-future-completion availability fallback
remain available.

**Live comparison.** Normal release GPU-feature CLI, thin LTO, one codegen unit,
`CARGO_BUILD_JOBS=4`, on the main Hyprland `wayland-1` compositor (2880×1800,
scale 1, 120 Hz; AMD GPU device `0xe281`). A private copy of the attribution
fixture uses the glass profile and a 596×512 launcher. Its first replay has 42
primitive, 17 text, 17 icon, one control and one scrollbar commands. Three fresh
process pairs per mode run baseline then candidate; each process opens/closes
the launcher four times using native virtual-pointer clicks after startup
settles. CPU forces SHM (`MESH_RENDER_GPU=0`); GPU uses
`MESH_RENDER_GPU=1`. All 48 opens are valid; sampled rustc count is zero
throughout. The user left the pointer idle during capture.

| Mode / endpoint | Baseline first, 3 | Candidate first, 3 | Baseline later, 9 | Candidate later, 9 |
| --- | ---: | ---: | ---: | ---: |
| CPU input → first buffer commit, ms | 459.564–514.307 | 117.309–140.671 | 60.221–125.888 | 75.760–108.729 |
| GPU input → first buffer commit, ms | 482.192–507.992 | 57.929–69.839 | 62.399–80.300 | 44.820–80.934 |
| CPU synchronous child preparation, ms | 358.856–400.908 | 19.134–24.600 | 3.305–7.329 | 3.946–8.844 |
| GPU synchronous child preparation, ms | 427.386–448.893 | 10.133–11.062 | 3.905–6.242 | 2.774–6.442 |
| CPU icon commands, ms (nested) | 340.347–378.198 | 0.407–0.560 | 0.153–0.336 | 0.204–0.419 |
| GPU icon commands, ms (nested) | 418.843–439.554 | 0.357–0.419 | 0.354–0.534 | 0.186–0.457 |

Both sides enable the same built-in profiling and Wayland protocol capture.
The endpoint is the newly created popup's first non-null buffer attachment and
following `wl_surface.commit`, timed from native pointer press; it includes GPU
completion up to commit, not physical presentation. Collector/pipe receipt
adds small overhead. This measures initial UI responsiveness: asynchronous
icons can arrive after the first commit. No separate uninstrumented speedup is
claimed, and the overlapping later-open ranges establish no warm-path gain.
The excluded CPU pilot missed the launcher while the pointer was moving.

**Validation.** Release renderer: **343 passed**, 16 ignored; release
GPU-feature shell: **1,034 passed**, 37 ignored, including the corrected
resource-completion pixel oracle. Final icon suite: **35 passed**; production
icon integration suite: **5 passed**. The final release GPU-feature CLI builds
successfully; formatting, shell syntax and diff checks pass. The
production renderer tests exercise cold lookup, blank pending pixels, eventual
file pixels, consumer-only wakeups, separate catalog identities, terminal
missing settlement, a busy committed-registry mutex, prepared Material glyphs
and relative file names. The Settings scroll pixel oracle now delivers resource
completion through the runtime repaint path before comparing retained and full
frames: the first broad run caught a reference-capture race (156 pixels), while
the isolated and broad reruns passed before that fixture correction. Pixel
equality and the minimum shifted-frame assertion remain unchanged.

**Evidence.** Ignored `profiles/launcher-fix/` holds `compare.py`,
`analyze_compare.py`, private fixture/config/state, all 12 logs and protocol
JSONL/marks/load records, `results.json`, `summary.txt`, build/test logs and
preserved binaries. Baseline is `7cfff4c6`, SHA-256
`960960da0358fa9382b31df07c9a8cee9faba18c50a16e16a9fa84c5ef1cc321`;
the as-measured candidate SHA-256 is
`fb470d2ca326ac93db7ebc9d89b9e8d5f7f94942626abbd5d9a79cccadcb7606`.
After capture, file-name compatibility, shared-font cache accounting and
redundant ready-delivery reservation fixes and live-registry warning deduplication
were added; they do not change the
measured cold host-name dispatch. The final binary is kept separately as
`candidate-final` (SHA-256
`7fafb453c708ba17febe296dd95d46626d8489bc43905ed49cc3163d4dc88c0f`).
Capture/analysis reuse the helpers in
`profiles/launcher-attribution/`; this is a new paired comparison, not a reuse
of the earlier attribution timing ranges. There is no automated latency budget
for this live launcher endpoint; `tools/check-performance` now includes the
production icon regression suite.

## 2026-10-26 — hiding surfaces unmap when their exit settles

**Change.** A hiding surface previously stayed mapped for its root's longest
opacity transition, which on violet-glass is the theme's default
`--animation-duration-medium` (280 ms), whether or not anything was still
animating. The component now reports `exit_settled` once it has painted its
`mesh-surface-exiting` styles with no transition or keyframe animation still
running, and the shell unmaps it then; the root duration remains the upper
bound. The glass dashboard and wallpaper picker scrims now exit with
`--animation-duration-fast`, like their panels; their 280 ms scrim fade was
the longest exit transition actually running.

**Measurement.** `glass_exit_settles_before_the_root_opacity_duration`
(release, GPU feature; the test paints every 8 ms against the real violet-glass
theme), three runs: dashboard 115.4–116.6 ms, picker 115.2–116.9 ms from
`set_surface_exiting(true)` to settled, against the previous fixed 280 ms
unmap delay. With the core change alone (scrim still 280 ms), the dashboard
settled at 309 ms in a debug run, so the bound still applied. Not measured
live; the compositor sees the unmap one loop turn after the settling paint.

Validation: release GPU-feature shell lib 1,036 passed / 37 ignored / 0 failed;
`hide_surface_unmaps_once_the_exit_settles_before_its_deadline` covers the
shell wake and unmap.

## 2026-10-26 — no tooltip overlay reserve when popups are available

**Change.** Every non-window layer surface was inflated by a tooltip overlay
reserve (200 px below the content, and up to 352 px of width) so inline
tooltips could paint outside the content box. Tooltips that leave the content
box already promote to `xdg_popup`s (the dock, whose bottom anchor drops the
reserve, relied on that). `surface_geometry_with_overlay_reserve` now takes
`popup_supported` and adds no reserve when the presentation backend supports
popups; compositors without `xdg_popup` keep it as the fallback.

**Measurement** (layer sizes the shell configured; nested Hyprland 0.56.2,
1280×800 headless output at scale 1, release, CPU/SHM, glass profile; one run
each, sizes are deterministic):

| surface | before (`61d390af`) | after | pixels |
| --- | --- | --- | --- |
| `@mesh/glass-bar` | 1272×248 | 1272×48 | −80.6% (315,456 → 61,056) |
| `@mesh/glass-widgets` | 1280×520 | 1280×320 | −38.5% (665,600 → 409,600) |
| `@mesh/glass-dock` | 1280×114 | 1280×114 | unchanged (bottom anchor) |

Each SHM slot and GPU target scales with those pixels (bar: 1.26 MB → 0.24 MB
per 4-byte buffer at scale 1, times the slot count and scale²), as do
full-buffer clears/presents and the compositor's blending of the transparent
area. Steady-state damage is unchanged: content damage never covered the
reserve, except while an inline tooltip showed. No frame-time claim was
measured.

Live check: hovering the bar clock shows its tooltip as a child popup
(`::mesh-tooltip` child surface) below the 48 px bar; the calendar still opens,
closes and reopens on three clicks without pointer motion.

Validation: shell lib 1,036 passed / 37 ignored (new
`no_reserve_when_tooltips_can_be_popups`; the settings mount test now expects
its 700 px layer instead of 900 px).


## 2026-10-27 — Settings touchpad scrolling: docked versus window role

area: Settings scroll attribution; no rendering optimization or speedup claim

After the surface-state correctness fix, release, CPU raster, stage profiling
disabled, `d9_settings_scroll_frame_gate` with `MESH_SCROLL_GLASS=1`. Three
interleaved docked/window pairs on the development desktop.
`MESH_SCROLL_WINDOWED=1` promotes the same component and binds paint to the
920×900 extent. The docked role retains its authored 920×700 panel and margin;
these are role comparisons with different visible extents, not an isolated
before/after optimization measurement. The Appearance fixture seeds 240 icon
themes and font families, displays bounded resource rows and theme cards, and
drives 60 touchpad finger frames plus 30 momentum frames. Retained plans report
168 nodes and 187 commands.

| Role | Frame p50 across runs | Frame p90 across runs | Passes / frames | Restyles after ownership |
| --- | --- | --- | --- | --- |
| Docked | 4.522–6.772 ms | 7.047–10.597 ms | 90 / 90 | 0 |
| Window | 6.182–9.891 ms | 8.450–14.131 ms | 90 / 90 | 0 |

Every run passes the gate's one-paint-per-frame and no-restyle assertions. No
display entries are rebuilt; commands rebuilt over the whole gesture are 324
for docked and 320–324 for window. The ranges overlap and the viewport differs;
these results do not diagnose or resolve the user's live GPU/presentation lag.
That follow-up stays in `docs/BACKLOG.md`. Logs are under
`/tmp/mesh-settings-scroll-{docked,window}-{1,2,3}.log`.

## 2026-10-27 — S04 shared CSS/value/keyframe lowering and reload reuse

The CSS parser already served themes and components; the remaining repeated
work was source lowering during validation/reload and duplicate value/stop
representations. `parse_stylesheet` now returns immutable shared lowerings from
a per-thread LRU bounded to 16 entries and 8 MiB of retained source/AST payload.
Source text and absolute source offset identify an entry; input is limited to
2 MiB and 64 nested delimiters. Reference classification is stored once per
lowered declaration. Components re-export that classification and both theme
and component stops use one generic keyframe representation, with runtime
projections retaining authored recipes or validated easing as appropriate.
The duplicate component keyframe-property check is removed; shared lowering
owns that validation. Existing typed token resolution and clone-detachment
semantics remain in place rather than adding another graph/cache authority.

**Measurement:** `nix develop`, Rust 1.98.1, workspace release profile (thin LTO,
one codegen unit), three repeated runs of
`cargo test --release -p mesh-core-theme --lib measurement -- --ignored --nocapture --test-threads=1`.
The control forces the current lowering implementation to parse each time;
the comparison warms one lowering then checks shared pointer identity on every
read. These compare uncached/cached lowerings, not old/new full shell reloads.
Each source has 30 control and 30 warmed reads per run. All seven tracked theme
packs are included (both mesh-default modes: eight CSS files), plus generated
1/10/100 KiB sources containing distinct simple selectors and two declarations.

| Source/workload | Uncached p50 | Shared p50 | Uncached p95 | Shared p95 | Retained source/AST payload |
| --- | --- | --- | --- | --- | --- |
| Eight shipped CSS files, 11,332–13,833 bytes | 506.989–632.846 µs | 1.188–2.375 µs | 533.111–979.546 µs | 2.374–2.375 µs | 76,793–81,770 bytes/file |
| Synthetic 1,062 bytes | 61.741–64.116 µs | 1.188 µs | 68.865–87.863 µs | 2.375 µs | 19,191 bytes |
| Synthetic 10,243 bytes | 1.292–1.371 ms | 1.188–2.375 µs | 1.321–1.776 ms | 2.375 µs | 177,091 bytes |
| Synthetic 102,446 bytes | 84.623–87.183 ms | 3.562 µs | 93.851–99.505 ms | 3.562–4.749 µs | 1,695,123 bytes |

Warmed batches execute zero parser/lowering passes versus 30 in each control
batch. Byte accounting uses string/vector capacities, excluding allocator
headers and cache administrative storage. Allocation counts were not measured.
The large synthetic cold parse remains expensive; this change removes repeated
lowering rather than claiming to optimize that cold path. No speed threshold
was added; `css_reload_reuse_measurement` is an ignored measurement workload.

`typed_token_dependency_measurement` compares recursive scalar alias resolution
with existing shared typed reads on cloned immutable themes. Matrix: 10/100/1,000
tokens; requested chains 1/5/20 (clipped to nine links for the ten-token graph);
10/50/200 synthetic consumers, each reading the same inherited alias 100 times.
Consumers are repeated readers, not rendered/layout trees. Representative
three-run elapsed ranges:

| Tokens / links / consumers / reads | Recursive control | Shared typed reads |
| --- | --- | --- |
| 10 / 1 / 10 / 1,000 | 306–334 µs | 94–103 µs |
| 100 / 5 / 50 / 5,000 | 4.065–4.131 ms | 263–277 µs |
| 1,000 / 20 / 200 / 20,000 | 86.038–88.902 ms | 1.068–1.081 ms |

Each warmed graph retains one alias entry and all measured reads hit it;
results preserve numeric type. Mutation detaches the resolution cache and the
unchanged clone retains its original typed result. These are parser/lookup
measurements, not end-to-end theme switching, layout, frame-gap or allocation
measurements. The rejected-experiments table and the October 13 D7 token-cache
record were reviewed; no rejected computed-style sharing approach was revived.

Validation: theme/component debug suites 48/109 passed, no failures; generated
selector/alias/keyframe projection parity and invalid-source tests pass, with
both entry-count and retained-byte eviction, exact offsets, invalid-edit reuse,
source limits, clone sharing and mutation detachment covered. Both release
measurement workloads passed three times. Shell theme tests: 32 passed, one
ignored; component interaction/animation tests: 47 passed, two ignored.

Final recovery verification: `package_recovery_restores_the_published_theme_change_document`
passed, proving committed detail cursors survive rollback and candidate cursors
become stale. The three transport regressions also passed after adding negative
cursor rejection. `git diff --check` is clean for this change.

## 2026-10-27 — Locale catalog baseline (partial S05 measurement)

Release `locale_catalog_workloads`, three consecutive runs, 30 samples each:
JSON parse plus compilation for 100 / 1,000 / 4,000 keys (2,691 / 27,891 /
114,891 bytes) had p50 ranges 0.025–0.045 / 0.335–0.359 / 1.440–1.478 ms
and p95 ranges 0.037–0.069 / 0.385–0.559 / 1.775–1.856 ms. Bulk module
projection with a two-locale chain at 4,000 keys took p50 0.590–0.595 ms
(one layer) or 0.874–0.933 ms (five overlapping layers); p95 ranges were
0.663–1.044 and 1.165–1.337 ms respectively. Preparing 4 / 40 / 400 catalog
sources, each reading the same warm 100-key file, took p50 0.158–0.165 /
1.532–1.591 / 16.454–19.375 ms over ten samples; p95 0.205–0.265 /
1.642–2.087 / 19.230–22.653 ms. No before/after improvement or gate is claimed.

The 2026-09 audit's proposed 10,000/100,000-key single catalogs exceed the
current 4,096-entry admission bound. Module translators now borrow their IDs,
and module projection traverses layers in precedence order instead of rebuilding
an all-key set. Allocation counts, per-component mount costs, more fallback
shapes and separate unchanged/one-file-edit reloads remain unmeasured; S05
stays open.

## 2026-10-27 — Locale translator and reload baseline

Release `locale_catalog_workloads`, three runs. Constructing a borrowed module
translator and resolving one key for 1,000 instances took p50 0.057–0.062 ms
and p95 0.064–0.071 ms, with 10 or 100 catalog keys (30 samples each).
Preparing 400 separate warm 100-key files took p50 17.378–19.578 ms and p95
20.685–23.448 ms; rewriting one file before each preparation took p50
18.580–19.168 ms and p95 20.988–25.299 ms (10 samples each; write excluded).
Four and 40 files took unchanged p50 0.163–0.165 / 1.596–1.704 ms and edited
p50 0.169–0.180 / 1.609–1.663 ms. The loader currently reparses every source
in either case. This supplements the preceding baseline; allocation counts,
peak memory and additional fallback shapes remain open. No optimization or
gate is claimed.

## 2026-10-27 — Locale workload process memory

Three release runs of the complete `locale_catalog_workloads` test process
under GNU `time` reported peak RSS of 9,924–10,060 KiB. This is a whole-process
high-water mark across the combined workload, not per-case allocation or peak
attribution; those measurements and additional fallback shapes remain open.

## 2026-10-27 — Locale allocation and fallback measurements

Release `locale_catalog_workloads`, three runs of 30 samples per case unless
noted. A synthetic 100-key projection over 10 fallback locales and 20
fully overlapping layers per locale took p50 0.268–0.277 ms and p95
0.285–0.439 ms; the harness also measures 2/5/10 fallbacks and 1/5/20 layers.
A 100,000-unique-key projection spread across 25 catalogs of 4,000 keys took
p50 54.047–55.664 ms and p95 65.123–67.189 ms (10 samples). Those synthetic
chains are stress shapes, not a claim about normal locale selection.

With the opt-in counting allocator, each 4,000-key parse/compile made 16,679
allocation/reallocation calls; a five-layer 4,000-key projection made 8,024,
and the 100,000-key projection made 200,032. Constructing and querying 1,000
borrowed translators made zero. Preparing 4/40/400 distinct 100-key catalog
files made 1,771/17,686/176,809 calls for both unchanged and one-edited cases.
Counts were stable at p50 and p95 across three runs. Timing baselines above
were measured without allocator instrumentation. GNU `time` reported whole-
process peak RSS 41,752–42,748 KiB for the expanded combined workload, not
per-case peaks. These measurements close S05's parsing and projection baseline;
full component-mount and per-case RSS attribution were not measured. No
performance improvement or gate is claimed.

## 2026-10-27 — S05 measurement scope clarification

The preceding entry closes S05-PERF-001 and S05-PERF-003's catalog projection
and reload measurements. S05-PERF-002 remains in the backlog: the borrowed
translator microbenchmark does not measure full component mounting.

## 2026-10-27 — Localized child-component mount baseline (S05-PERF-002)

Release `localized_component_mount_workload`, three consecutive runs, five
samples each: one / 100 / 1,000 sibling components, each resolving one key from
its owning module's 10- or 100-key English catalog. The root runtime and
catalog setup are excluded; the timed `build_tree` creates child runtimes,
executes their templates, and builds the tree. For 10 keys, per-run medians
were 0.578–1.197 / 52.024–112.936 / 1,164.502–1,176.720 ms; for 100 keys,
1.256–1.554 / 121.496–135.730 / 1,234.663–1,245.880 ms. These are complete
child-mount costs, not isolated translator costs. Samples were unpinned and the
first one-component sample included cold font setup; no speedup or gate is
claimed.

Three separate allocation-profiling builds/runs, five samples each, counted
thread-local allocation/reallocation calls during `build_tree`. At 1,000
components, the per-run medians were 4,976,212–4,976,239 calls and
1,078,710,888–1,079,152,608 allocated bytes with 10 keys, versus
5,789,132–5,789,232 calls and 1,124,364,088–1,126,016,520 bytes with 100 keys.
Those are cumulative allocated bytes, not resident or retained memory. The
translator-only benchmark above showed zero allocations; these figures include
all child runtime and tree setup and do not isolate the catalog's contribution.

## 2026-10-27 — Share per-module locale resolvers within a surface

Release `localized_component_mount_workload`: 1,000 sibling components each
resolve one key from a shared 100-key module catalog. Three runs with five
interleaved uncached/shared samples each had uncached per-run medians
1,183.351–1,207.838 ms and shared medians 1,141.926–1,162.812 ms; individual
sample ranges overlapped (uncached 1,164.731–1,251.901 ms; shared
1,129.312–1,188.303 ms). Timing was unpinned and shows a modest, noisy
improvement. Three separate allocation-instrumented runs of the same workload
reported 5,791,159–5,791,190 allocation calls and 1,125,062,240–1,125,569,400
cumulative allocated bytes uncached, versus 4,879,179–4,879,241 calls and
1,071,845,440–1,072,843,328 bytes shared. The checked gate is
`localized_mount_shared_resolver_allocation_gate`; cumulative allocated bytes
are not retained memory. Cache entries are capped at 128 per surface and
cleared when its locale/catalog snapshot changes. A test checks same-locale
catalog replacement and module separation. Other child-runtime and tree setup
still dominates mount cost; the broader attribution item stays open.

## 2026-10-28 — Desktop widget resize investigation

Area: glass widgets, component rebuild and CPU raster. A temporary release-mode
probe dragged the media resize handle over 100 one-pixel diagonal steps on a
1920×1000 test surface, painting after each move. In two runs with 99 tree
builds, input p50/p90 was 0.72–0.74/1.26–1.53 ms and CPU raster frame p50/p90
was 33.47–35.10/40.27–42.94 ms. Profiling attributed 23.37–24.03 ms per frame
to paint and 3.70–4.13 ms to tree build; layout was 0.29 ms in the second run.
A third run reached the persisted size limit and is not comparable. This is
an offline CPU test, not a live GPU or compositor measurement; no causal claim
about the observed desktop lag or performance improvement is established.
No gate or implementation change accompanies this investigation.

## 2026-10-28 — Bound filesystem wildcard matching and recheck CPU gates

Area: filesystem capability patterns. Recursive partition search is replaced by
constant-space iterative wildcard matching; retries advance the input, bounding
work polynomially. Literal path segments retain direct string equality.
Generated short Unicode patterns match the former recursive reference, and
32/128/512-length adversarial cases assert a comparison-count bound.

Release (thin LTO, one codegen unit), this development machine, CPU 2 pinned,
three runs of 100 synthetic 16-wildcard nonmatches: segment matching took
148.465–151.891 ms with the recursive reference versus 0.003562 ms iterative;
path matching took 72.252–77.016 ms versus 0.007124–0.008312 ms. The segment
pattern repeats `*a` sixteen times followed by `b`, against sixteen `a`s;
the path pattern uses sixteen `**/a` pairs followed by `b`, against sixteen
`a` segments. Desktop and concurrent builds were active. These are adversarial
measurements, not normal filesystem throughput. The capability release suite
passes 17 tests (two ignored); `filesystem_glob_nonmatches_have_polynomial_work`
is the structural gate.

Separately, checkpoint `36b012fe` passes the existing CPU raster gates in three
release runs pinned to CPU 2: `d9_glass_dashboard_open_p90_ms` 43.511–47.044 ms
(budget 100), `d9_glass_dock_frame_p90_ms` 9.611–9.941 ms (budget 16.7), clock
p90 4.354–5.003 ms. Dashboard uses twelve mount/service/first-raster samples at
1920×1080; dock uses ten pinned and 150 installed apps, 2880×180, 53–55 frames.
These are current baselines, not improvements attributed to this change.
The stale dock/dashboard failure items leave the backlog. A grain-interior
renderer candidate was discarded before performance claims because the current
material has no grain; no renderer optimization is shipped here.

## 2026-10-28 — Attribute missing-instance storage recovery allocations

Area: localized component mounting and scoped storage. Sampling the combined
mount workload attributed about 31% to opening storage and 27.5% to missing-file
recovery (inclusive samples, not isolated phase timings). Recovery previously
constructed a full path and lossy filename for every sibling before rejecting
unrelated entries. It now checks the filename bytes first and only constructs
paths for matching temporary recovery candidates. Recovery order, revision
selection and validation are unchanged. Fifteen scripting storage tests pass,
including unrelated newer temporary files and non-UTF-8 sibling filenames.

Three paired allocation-count runs opening 1,000 missing frontend instance
stores beside 1,000 sibling lock files counted exactly 4,055,900 calls and
766,875,900 cumulative bytes before versus 2,055,900 calls and 178,875,900 bytes
after. This isolated harness uses the actual storage filesystem implementation
with the unused Luau adapter omitted, optimized rustc with debug dependency
rlibs, and identical allocator instrumentation on both sides. These are
allocation measurements, not release latency or retained-memory claims.
The debug shell `allocation-profiling` gate
`missing_instance_storage_dense_directory_allocation_gate` passes three fresh
processes at 2,056,900 calls / 178,560,900 cumulative bytes; minor path-length
variation changes byte totals. Its 2.5-million-call threshold excludes the
old loop. Broader runtime and tree setup costs remain open in the backlog.

## 2026-10-28 — Live widget resize GPU replay

Added `live_desktop_widget_resize`: isolated shell, fixed service data, 100
one-pixel diagonal moves at intervals of at least 16 ms, with handle and card
geometry assertions. Release with GPU feature, current development desktop,
Hyprland 0.56.2-b: one successful run recorded 92 tree rebuilds, 70 GPU commits,
and 34.477 ms inter-commit p90. Widget render p90 was 11.270 ms; mean tree build
2.710 ms, layout 0.271 ms and scene paint preparation 0.830 ms. This is a single
baseline, not an improvement measurement. The replay namespace does not match
the installed hyprglass rule, so hyprglass cost and physical display latency
remain unmeasured and the live-resize investigation stays open. A first run
outside the Nix environment used CPU/SHM because libEGL was unavailable; it
must not be interpreted as GPU evidence. Running through `nix develop` enabled
the successful GPU path. The profiling guide documents the command and limits.

## 2026-10-28 — Integration verification after storage recovery change

Current debug shell component memo suite passes 16 tests (two ignored), and
interaction/animation passes 48 (two ignored). The Python performance-gate
suite passes six tests and profile-report passes one. All pending planning
notes remain linked from the backlog. The live-resize and broader component
mount items remain open; this work fixes a measured allocation hotspot and an
animation geometry defect rather than claiming those whole areas are complete.

Machine for the preceding October 28 verification records: x86_64 AMD Ryzen 7
7840HS with Radeon 780M Graphics, 8 cores / 16 threads, boost enabled.

Supplementary whole-mount verification: three alternating release processes per
side, fresh `XDG_STATE_HOME` for each process, five interleaved resolver modes
per case, 1/100/1,000 siblings and 10/100 catalog keys. Shared-resolver 1,000-child,
100-key per-run medians were 1,188.455–1,269.459 ms before versus
1,036.672–1,259.845 ms after; sample ranges were 1,152.025–1,308.750 versus
1,017.680–2,138.091 ms. Unpinned with concurrent compilation/desktop activity;
the before binary was CPU-only and the after binary GPU-enabled, although this
workload only builds trees. The overlap and feature difference preclude a
whole-mount latency improvement claim. All six workload processes passed.

## 2026-10-28 — Frontend host setup attribution and rejected preallocation

Release, thin LTO / one codegen unit, Ryzen 7 7840HS, CPU 2 pinned. New ignored
`frontend_host_setup_workload` measures seven samples of initializing 1,000
frontend contexts with `locale.read`; constructors and storage opening are
excluded. Contexts are destroyed and the shared VM collected between samples.
Three alternating baseline/candidate process pairs measured per-run medians
110.206–116.736 ms before versus 113.892–115.791 ms with known-capacity Luau
host/environment/self tables. Individual samples spanned 99.486–120.467 ms
versus 104.654–127.165 ms. Desktop and compilation remained active. There is
no repeatable win; the candidate is reverted and the attribution workload
retained. An earlier three-run baseline alone was noisier (122.949–130.754 ms
medians) and is not the paired comparison. Lazy installation of `self.storage`
was rejected before implementation because it changes `rawget`/`pairs` table
shape. Neither experiment changes the shipped scripting API.

## 2026-10-28 — Bounded date/time formatters and prepared theme details

Area: locale clock formatting and theme service detail transport. Reviewed the
rejected-experiments table and existing plural/decimal formatter caches first.
Date/time formatting now reuses ICU objects per thread, locale key and style:
five date styles and two time styles, each holding at most eight locale keys;
keys longer than 256 bytes bypass retention. Wall-clock conversion and locale
validation still run on every call. Outputs, hour-cycle extensions, error
ordering and invalid inputs are checked against the former constructors.

Theme transport exposes immutable `PreparedDetails` with shared serialized
UTF-8 storage. The shell retains two source-validated slots, for the current
snapshot and latest change. Each retains documents only up to 8 MiB of encoded
source; larger documents remain readable without retention. Complete source
Value equality includes catalog, settings and resource changes, and revalidates
after profile recovery. This still assembles the full current snapshot Value
on each snapshot page read; no whole-shell or change-proportional claim is made.

**Measured:** Nix development environment, Rust 1.98.1, workspace release
profile (thin LTO, one codegen unit), Ryzen 7 7840HS, root integration retiming
pinned to CPU 2, three fresh processes per workload. Each process alternates
seven baseline/candidate samples. Desktop activity and concurrent compilation
remained active. Baselines reproduce the former implementation in the same
executable; these are focused comparisons rather than old/new shell binaries.

| Workload | Before per-run median range | After per-run median range |
| --- | --- | --- |
| 2,100 date/time calls: en-US/sk/ar, 100 clocks, five date/two time styles | 4.407–4.555 ms | 1.113–1.159 ms |
| Theme: 16 tokens, 2,251 bytes, one page | 5–10 µs | 2 µs |
| Theme: 512 tokens, 71,607 bytes, 18 pages | 2.494–4.447 ms | 0.093–0.147 ms |
| Theme: 4,096 tokens, 576,463 bytes, 141 pages | 176.491–199.262 ms | 7.185–7.357 ms |

Date/time per-run median ratios were 3.834–4.064×; large-theme ratios were
24.562–27.209×. Formatter individual samples ranged 4.262–6.991 ms before
and 1.109–1.895 ms after. Large-theme individual sweeps ranged
167.200–235.772 ms before and 6.103–11.679 ms after. Theme preparation and
source assembly are excluded; each candidate page includes complete source
Value equality. Formatter timing starts after clocks are resolved. No retained
memory or end-to-end UI latency measurement accompanies these figures.
Logs: `/tmp/mesh-date-time-integrated-{1,2,3}.log` and
`/tmp/mesh-theme-details-integrated-{1,2,3}.log`.

**Gates:** `cached_date_time_formatter_speedup` and
`prepared_theme_details_speedup`, both at least 2×, registered in
`tools/check-performance` and `config/performance-baseline.tsv`.

Validation: locale debug suite 30 passed / three ignored; theme debug and
release suites each 50 passed / three ignored; shell `theme` filter at two
threads 66 passed / two ignored. Coverage includes UTF-8 page boundaries,
immutable document revisions, locale/style separation and eviction, uncached
oversized documents, settings changes without a rendered-theme revision, and
profile recovery after candidate details have populated the cache. All six
root release workload processes pass. Shell-script syntax and `git diff --check`
pass. Locale strict clippy reports existing warnings outside the changed logic;
unrelated cleanup is left alone. The two completed audit items leave the backlog.

## 2026-10-28 — Child-prop refresh and callback write batches

Recorded non-loop child prop bindings now reevaluate typed inputs without
running the parent template. Refresh recipes are indexed by persistent child
instance identity, not pre-annotation node IDs. Repeated writes queue the latest
child refresh until paint so intervening input retains painted geometry and
node identities. Existing runtime prop normalization, precedence and callback
routing remain authoritative. Child structural changes use conservative style,
layout, interaction, semantic and retained-index reconciliation; the child
subtree still rebuilds. Missing coverage, structural parent readers, loop
component references, two-way props and handler changes retain the rebuild path.

Cross-component callback/live-reference synchronization now returns the dirty
neighbor instance keys and patches those writes in the same batch. Previously
any such write forced narrow template evaluation even when its readers were
covered. This is the callback path used by desktop size controls. Settings
Audio again binds translated labels directly with `t(...)`, removing its
identifier workaround. Remaining child-native patching stays in the backlog.

Debug verification: 54 component-related tests pass (three ignored), including
batched computed props, nested service-driven structure, child state, script
overrides, invalid host values, expression failure, missing recipe coverage,
mixed child/list changes, and two callback writes before one paint. Retained
verification also passes 23 memo tests (two ignored), four live-binding tests,
19 focus/pseudo-state tests, and the real Settings volume and widget playback/
resize regressions. The compiler suite passes 94 tests; its Settings fixture
now includes the already-shipped Keyboard page and eight watched files. Earlier
failed assertions compared integer and float JSON encodings or expected the
old sibling-memo visit; the list-pixel fixture now bounds its surface geometry
instead of conflating a shrink/configure correction with list patching.

An intermediate release candidate refreshed child boundaries but did not batch
neighbor callback writes. Three alternating native/replay namespace pairs with
and without the test-only forced-rebuild switch still recorded 61–78 parent
builds per 100-step resize, so that candidate did not solve live rebuilds.
Native patched render p90 was 13.882–16.516 ms versus native forced
14.615–49.241 ms; GPU commit interval p90 48.732–55.361 versus 51.722–139.133 ms.
These overlapping, contention-affected ranges do not establish an improvement.
The callback batching fix follows this finding; final measurements follow.


## 2026-10-28 — skip idle maintenance wait after shell shutdown

`working tree` · area: shell event loop and shutdown scheduling

An accepted shutdown effect previously completed the normal frame and entered
the event wait before the loop condition was checked again. The loop now exits
after dispatch or effect processing observes shutdown, before rendering and
waiting. The scheduler also returns zero immediately for a shutting-down shell.
Component, provider, presentation and worker teardown still use the existing path.

**Measured.** Debug test profile (unoptimized with debuginfo), three isolated
zero-component shells per side, one IPC shutdown message passed through the real
message handler and effect scheduler, four maintenance deadlines parked two
seconds away, and an empty eventfd passed through the real poll helper:
2.000436–2.001317 s before versus 0.090236–0.237462 ms after. This isolates
request processing plus the unnecessary scheduler wait; it excludes compositor
work and provider teardown and is not a whole-process exit measurement.
`shutdown_request_does_not_wait_for_idle_maintenance` asserts zero scheduled
wait in every run; the baseline failed with three near-two-second deadlines.

**Verified.** All five shutdown-filtered tests pass, covering signal delivery
and wakeup, watcher shutdown, quiescing rejection, the new wait regression,
and idempotent teardown through all phases. Architecture and lifecycle docs
record prompt transition from accepted shutdown to teardown.
The scheduler suite also passes (11 tests; two opt-in profiles ignored);
`git diff --check` passes.

## 2026-10-28 — Live resize after callback write batching

Release, GPU feature, thin LTO / one codegen unit, Ryzen 7 7840HS / Radeon 780M,
Hyprland 0.56.2-b, hyprglass 7fc3280. Three alternating runs of each of four
modes (native/replay namespace × patching/forced rebuild) use the same final
binary, fixed service data and 100 one-pixel diagonal drag steps spaced by at
least 16 ms. This compares binding patches enabled with the test-only
`MESH_RESIZE_FORCE_REBUILD=1` reference, not two independently built commits.
All twelve runs pass actual handle/card geometry and GPU-commit assertions.

| Per-run metric range | Native reference | Native patched | Replay reference | Replay patched |
| --- | --- | --- | --- | --- |
| Parent template builds | 79–84 | 0–0 | 79–86 | 0–0 |
| Widget render p90, ms | 12.072–13.555 | 11.773–16.103 | 12.789–14.713 | 11.125–14.587 |
| GPU inter-commit p90, ms | 35.562–49.884 | 36.377–55.162 | 38.339–49.379 | 32.422–49.247 |
| Widget GPU commits | 62–71 | 66–69 | 65–72 | 65–78 |
| Plugin contour rebuilds in drag window | 119–121 | 104–146 | 0–0 | 0–0 |

Parent `TreeBuild` stage mean was 2.704–3.232 ms native / 2.857–3.485 ms replay
in the reference and absent with patching; child subtree construction still
runs. The structural improvement is reproducible, but latency ranges overlap:
no overall frame-time or physical display-latency improvement is claimed.
Other builds and desktop activity remained active, and the replay driver is
not a physical pointer-to-display latency measurement.

In these final captures no other MESH layers were present (the independently
running shell had stopped). Hyprglass reports active layer support and ready
shaders. The native namespace records exactly three plugin glass-layer draws
per compositor frame; replay-suffix runs record zero, confirming that installed
rules exercise the plugin only in native mode. Earlier exploratory captures
had another MESH instance and yielded six versus three draws per frame; those
compositor-wide counters cannot isolate the widget. GPU stage-timer fields
reported `timersEnabled=false` despite a runtime option request, so their zero
values are discarded. The option was restored to its original zero value.
Compositor GPU-stage attribution remains in the backlog.

Final release verification passes 23 component memo tests (two ignored) and
the real Settings volume regression with retained-tree verification enabled.
The structural regression gate is
`child_callbacks_batch_parent_prop_writes_without_rebuilding_parent`.

Full current shared-tree debug shell run (`--test-threads=2`): 1,089 passed,
two failed, 39 ignored. Navigation popup animation passes its isolated rerun.
Sparse producer geometry fails again alone in debug on the forced-full reference
(1,026 expected nodes versus a two-node tree, `grow/1024/1024/0`); the same
regression passes in the final release GPU binary. The cause of that debug
failure was not established here, and the full debug matrix is not claimed
green. Other concurrent workspace edits were present during this validation.
The final native surface capture was 2880×320 on a 2880×1800, scale-1,
120.001-Hz eDP-1 output. Physical display latency remains unmeasured.

## 2026-10-29 — Rounded overflow clips no longer force the affine path on every descendant

Area: rendering, display list

`DisplayPaintNode::requires_affine_paint` treated every node under a rounded
`overflow` ancestor as affine, giving each a shader clip. A translated,
unscaled node whose box stays clear of every corner square of an axis-aligned
rounded clip (plus 2 px) now paints on the plain path: the rect clip already
applied to its command is exact there. Nodes with shadows, outlines, filters,
scroll-content coordinates or a scaled clip stay affine. Not benchmarked;
correctness is covered by a display-list unit test and the 364 render lib
tests. Measure with `navigation_hover_profile` before claiming a speedup.

## 2026-10-29 — Fully transparent compositing layers are rejected, not rasterized

Area: rendering, painter

A source-over layer at `opacity <= 0` with no filter now opens an empty-clip
`save` instead of an offscreen `save_layer`, so Skia culls the whole subtree.
The display list still keeps the nodes (`display_list_keeps_plain_opacity_zero_nodes_paintable`),
so the pop stays balanced and an animation out of zero opacity needs no rebuild.
Covered by `skia_effect_layer_at_zero_opacity_paints_nothing_and_stays_balanced`;
the 365 render lib tests pass. Not benchmarked.

## 2026-10-29 — Skia deferred cleanup after each GPU scene raster

Area: GPU residency

`GpuSceneRenderer::render` now calls `perform_deferred_cleanup(10 s)` after
drawing, so scratch textures unused for ten seconds leave VRAM. Cached image
residency is governed by the existing resource-cache limit and is unchanged.
It compiles and the render lib tests pass; the GPU tests need a device and were
not run here, so no live memory figure is recorded.

## 2026-10-29 — Constant-time runtime-generation counts

Area: frontend runtime, component memoization

`RuntimeGenerationIndex` now maintains the number of real runtime entries as
placeholders become registered and as the index is rebuilt or cleared. Memo
probes no longer scan all index entries merely to check that count. Repeated
registration and synchronization do not increment it twice.

On an AMD Ryzen 7 7840HS, `rustc -O` standalone code using the actual index
measured 10,000 count-and-subtree probes, pinned to CPU 2. Three interleaved
before/after process pairs each produced five samples. For 10, 100 and 1,000
registered children respectively, before ranges were 287–421, 1,057–1,431
and 9,156–13,931 µs; after ranges were 207–295, 214–282 and 219–309 µs.
Each index also had an unregistered root placeholder. There is no named gate;
these are isolated lookup measurements, not end-to-end frame timings.

Verified: both runtime-generation tests pass through the frontend runtime crate,
including placeholder, duplicate registration, synchronization, rebuild and
clear cases. The file also passes standalone generation tests.

## 2026-11-06 — Keep text layouts across icon revisions

Text renderers now assign generations to their font databases independently of icon-resource revisions. Installing a font database still clears shaped layouts and glyph caches and advances the text measurement revision. Icon-only publication no longer flushes those layouts.

**Measured:** workspace release profile, six interleaved samples of 100 warmed labels across ten simulated icon revisions, comparing explicit old-style layout clearing against retention. Clearing took 22.430–24.507 ms per sample; retention took 0.611–0.677 ms. `icon_revision_text_layout_profile` is an isolated synthetic measurement, not a whole-shell or presentation latency result; there is no relative timing gate. The regression checks cache hits after an icon revision and misses after database replacement. Release text tests: 19 passed, two ignored.

## 2026-11-06 — Retain authored style rules across theme changes

Theme invalidation keeps the component-source rule vector and its selector index; source and locale reloads still discard them. Theme-dependent style resolution, tree, layout, display list and pixels continue to rebuild. This removes repeated rule collection/index construction without assuming that a theme change preserves geometry or script output.

**Measured.** Debug profile (release could not be built with the available filesystem space), `theme_switch_frame_cost_profile`: real 920×900 Settings Appearance surface, ten invalidations and paints of the same theme per sample, three sequential process samples per version, not interleaved. First-paint means were 224.130–255.389 ms before and 230.826–237.068 ms after; profiled style-restyle means were 17.262–17.827 ms before and 15.448–16.726 ms after. The total ranges overlap; these samples do not demonstrate an end-to-end latency improvement or measure an actual theme selection, resource readiness or presentation. No timing gate. A regression checks rule-cache retention while changing theme tokens and repainting the new color.

## 2026-11-06 — Correction: retained theme rule summaries reverted

The preceding retained-rule experiment was reverted after further inspection: the same cache also holds selector-state, layout-state and animation summaries derived from the active theme. Keeping it unchanged can make later interaction or animation invalidation stale, even when the initial repaint test passes. The recorded timings describe the rejected prototype, not shipped behavior. A future attempt must separate source-derived rules/indexes from theme-derived summaries and test a switch that changes state selectors and animation declarations.

## 2026-11-06 — Separate source rule indexes from theme summaries

The retained-rule prototype above was replaced with a revision-keyed split: the source rule vector and selector index survive theme changes, while selector-state, layout-state and animation summaries are recomputed from the active theme and rule generation. Source and locale reloads still discard the index. `theme_switch_retains_source_rules_and_refreshes_theme_dependencies` gates rule-generation retention and checks that a theme switch adds and removes hover, layout and transition dependencies; theme token and scrollbar repaint regressions also pass.

**Measured.** Debug profile, `theme_switch_frame_cost_profile`, 920×900 Settings Appearance, ten same-theme invalidations and paints per sample, three alternating process pairs using the same binary and the test-only `MESH_PROFILE_RESET_THEME_RULES` reference. First-paint means: reset 225.056–242.579 ms, retained 222.689–225.954 ms. Profiled style-restyle means: reset 16.196–17.557 ms, retained 15.341–15.993 ms. This is not an actual theme selection or presentation/resource-readiness trace; the total ranges overlap, so no end-to-end speedup is claimed. Debug was used because available filesystem space was insufficient for a full release build; the gate is structural, not a timing threshold.

## 2026-11-06 — Prepare theme selections on a worker

During the live shell loop, theme selection, mode and token requests now compose candidates on a worker before the existing durable-settings transaction. The shell validates graph and activation generations, the current control-plane/profile revision and the selected source fingerprint before starting persistence; stale candidates are rejected. A worker panic is reported as a failed request. Without the shell event channel, synchronous preparation remains available to direct callers. `theme_selection_prepares_before_durable_commit_on_worker` structurally gates the two-stage path; stale activation and changed-source tests check rejection before persistence. The theme suite passed 41 tests, with three profiles ignored.

**Measured.** Debug profile (the available filesystem space did not permit a release build), `theme_worker_preparation_profile`, one Liquid Glass CSS fixture, ten alternating direct-preparation and worker-submission samples in each of three process runs. Warm direct preparation samples were 3.531–5.222 ms (first samples 14.736–15.271 ms); shell-thread worker submission was 0.708–1.072 ms. These are different scopes: submission includes candidate settings work and excludes worker completion, persistence, source validation, rendering and presentation. They establish where work runs, not a complete theme-switch latency or a relative end-to-end speedup. No timing gate.

## 2026-11-06 — Pending-resource counter experiment reverted

A per-consumer count of distinct outstanding resource subscriptions was prototyped to support appearance resource-readiness tracing. Duplicate subscriptions counted once and cancellation decremented the count; the focused broker test passed. Three alternating debug process pairs of `resource_completion_fanout_profile` (32 consumers, eight shared resource completions per batch, 1,000 batches) measured 16.359–17.672 ms without counts and 17.494–19.227 ms with them. The baseline and candidate were separately compiled debug binaries; no release or whole-frame result was measured. The always-on counter was reverted rather than charging every resource request for an unfinished trace. Readiness tracking remains open and should be opt-in or measured with a cheaper representation.

## 2026-11-06 — Opt-in pending-resource accounting

`ResourcePaintConsumer::with_pending_tracking` counts distinct subscribed jobs; completion decrements before publishing the repaint flag, and dropping a pending waiter also decrements. The ordinary constructor does not update counters. This is a building block for resource-readiness tracing, not a complete readiness or presentation signal: a later repaint can request more resources, and a compositor commit is not physical presentation. The broker tests cover deduplication, cancellation and completion ordering.

**Measured.** Debug profile, `resource_completion_fanout_profile`, 32 consumers, eight shared loads per batch and 1,000 batches; three alternating process pairs of separately compiled binaries. Normal untracked consumers took 16.087–17.526 ms before and 17.408–17.718 ms with opt-in support present but disabled. These ranges overlap; no release or whole-frame result is claimed. Tracking-enabled overhead has not been measured. Five broker tests passed, one profile ignored; no timing gate.

## 2026-11-06 — Opt-in resource counter cost

Follow-up to the opt-in pending-resource accounting entry: three alternating debug process pairs of the same `resource_completion_fanout_profile` binary (32 consumers, eight loads per batch, 1,000 batches) measured 17.838–19.078 ms with tracking disabled and 17.739–19.227 ms with tracking enabled. Ranges overlap; this workload does not establish a measurable tracking cost, and it is not a release or end-to-end frame measurement. `MESH_PROFILE_RESOURCE_PENDING=1` selects the tracked variant of this ignored test.

## 2026-11-06 — Theme worker transaction breakdown

Follow-up to the worker-preparation measurement: `theme_worker_preparation_profile` now separately times shell-thread source/revision validation, control-plane commit handling, and total transaction wall time. Debug profile, one Liquid Glass CSS fixture, 30 samples over three process runs: direct preparation 3.587–18.828 ms, worker submission 0.749–1.228 ms, completion validation and persistence-worker launch 0.787–1.549 ms, commit handling 16.054–32.069 ms, and submission through committed settings 43.773–65.802 ms. Direct preparation includes cold samples and is not an end-to-end baseline; transaction timing excludes visible component rendering, resource readiness, compositor commit and physical presentation. No relative gate.

## 2026-11-06 — Avoid repeated serialization in bounded theme transport

Bounded snapshots reuse the already computed full-document byte count for their initial size decision, and inline events return after their first size check. Large payloads still take the same pruning and size checks; threshold, escaped-Unicode and oversized parity tests compare the results with the previous algorithm, including detail revisions.

**Measured.** Workspace release profile, `bounded_theme_projection_profile`, 100 snapshot-plus-event projections per sample, six interleaved reference/candidate samples per process, three process runs. The 16-token fixture ranged 1.143–1.643 ms reference versus 0.788–0.971 ms optimized; the 512-token fixture ranged 24.481–29.732 ms versus 18.669–21.208 ms. Per-process median speedups were 1.433–1.502× and 1.320–1.364× respectively. The 512-token case is gated at 1.05× as `bounded_theme_projection_speedup`. These are isolated transport projections, not whole-shell selection or presentation timings. Release theme tests: 53 passed, four ignored.

## 2026-11-06 — Theme transport change in the commit fixture

The test-only `MESH_PROFILE_THEME_COMMIT=1` instrumentation was used around the one-theme Liquid Glass shell fixture to locate and then recheck the transport change. Debug profile, three sequential process runs per version, ten commits per run, not interleaved: theme-service publication ranged 14.910–26.463 ms before versus 10.014–23.398 ms after. The ranges overlap and the fixture has no visible component surfaces, so this does not establish a whole-switch improvement. The earlier paired release transport benchmark and its gate isolate the structural serialization reduction.

## 2026-11-06 — Reuse the conservative inline bound

The bounded theme snapshot now skips its final serialization when the existing conservative size bound already proves that adding the details descriptor fits. When the bound cannot prove that, the exact final check remains. Parity tests cover escaped Unicode, threshold-adjacent sizes and replacement of an existing details field.

**Measured.** Workspace release profile, `bounded_theme_projection_profile`, 100 snapshot-plus-event projections per sample, six samples in rotating reference/intermediate/candidate order per process, three process runs. For the 16-token inline fixture, the immediately preceding implementation took 0.799–1.275 ms versus 0.601–1.044 ms for the candidate, with per-process median speedups of 1.230–1.558×. For 512 tokens, ranges were 19.712–24.402 ms versus 19.831–24.539 ms and overlap; no large-payload speedup is claimed. The inline case is gated at 1.05× as `inline_theme_projection_speedup`; the existing 512-token original-reference gate remains. This measures transport, not presentation. Release theme tests: 53 passed, four ignored.

## 2026-11-06 — Skip serialization of unobserved theme events

Theme-change publication retains its complete change document for revisioned reads, but constructs bounded event payloads only when the delivery index reports an observer. Unknown component summaries remain conservative, and token-only observers still receive individual events. Tests cover token-only delivery, fallback subscribers, unobserved change details and oversized events.

**Measured.** Debug profile, `theme_worker_preparation_profile`, one Liquid Glass theme with no event subscribers, ten settings transactions per process, six alternating forced/gated process pairs using one binary. Median per-process change-event phase was 7.542–9.451 ms when forcing the previous event work and 2.303–2.996 ms with the subscriber gate. The forced variant is selected with `MESH_PROFILE_FORCE_THEME_EVENT=1`; this is an instrumented fixture, not a release or end-to-end presentation measurement, and no timing gate is claimed. Theme-filtered shell tests: 45 passed, three ignored.

## 2026-11-06 — Publish the already prepared authoritative theme state

Shell-origin theme publication now passes its already bounded authoritative payload through the common provider validation, optimistic-field reconciliation, state recording and delivery path without rebuilding it. External provider updates still normalize against the shell-owned theme. Existing provider-rejection and theme-publication tests pass; `authoritative_theme_publication_preserves_pending_bound_fields` checks pending command overlays.

**Measured.** Debug profile, `theme_worker_preparation_profile`, one Liquid Glass theme and no event subscribers, ten transactions per process, six alternating forced-normalization/reuse process pairs using the same binary and `MESH_PROFILE_THEME_PUBLICATION=1`. Per-process median snapshot-publication times were 4.964–5.675 ms with `MESH_PROFILE_THEME_NORMALIZE=1` and 0.151–0.185 ms with reuse. This isolates one synchronous publication phase; it is not a release or presentation latency measurement. The theme-filtered shell tests passed 45 tests with three ignored, and the pending-field regression passed separately. No timing gate.

## 2026-11-06 — Authoritative theme publication in the transaction fixture

Follow-up to the prepared-theme publication entry: debug profile, the same one-theme `theme_worker_preparation_profile` fixture, ten transactions per process, four alternating forced-normalization/reuse process pairs of one binary without per-phase instrumentation. Process medians were 13.341–14.286 ms versus 8.790–9.256 ms for commit handling, and 40.865–42.004 ms versus 35.887–38.767 ms for submission through settings commit. This fixture has no visible surfaces and excludes paint, resources and compositor presentation; it is not an end-to-end user-perceived switch measurement. No timing gate.

The authoritative-theme publication change above is now structurally gated by `authoritative_theme_publication_builds_payload_once` in `tools/check-performance`. It counts builds in the current test thread and asserts exactly one; the pending-field regression runs independently. Both focused tests passed in debug.

## 2026-11-07 — Windowed `{#for}` lists

`windowed_list_profile` (ignored measurement in `component/tests/integration/scroll_contract.rs`): debug profile, one `<scroll>` holding a 2,000-row list of 20 px rows (one `<box><text>` each) in a 120×100 viewport, five fresh components per variant, CPU raster at scale 1.0, reduced motion. Unwindowed: first paint 2,874–3,398 ms, scroll frame (20 consecutive 30 px `TwoFingerScroll` + paint, mean per frame) 79.9–94.8 ms. `window=20 overscan=2`: first paint 12.0–21.6 ms, scroll frame 3.15–3.95 ms. That is about 200× on first paint and about 25× per scroll frame at this size. Debug profile only, one workload shape, no compositor or GPU presentation; the scroll frames include the rebuilds that move the window. Spacer-only extent matches the unwindowed list (`windowed_list_rebuilds_its_window_around_the_scroll_position`). No timing gate yet; the launcher and Settings lists have not adopted `window`, so their gain is unmeasured.

## 2026-11-07 — Plain long lists with automatic windowing, and the debug-profile caveat

The earlier windowed-list entry used the debug profile, which overstated the cost by roughly 12× (a debug-only `caller_lineage_fingerprint` walk alone was ~18% of a debug scroll frame). Re-measured with `--profile profiling` (release plus symbols), same `windowed_list_profile` workload (one `<scroll>`, list of 20 px rows, 120×100 viewport, CPU raster, reduced motion, three fresh components per variant; the first sample of a process includes one-time warm-up):

- Before automatic windowing, a plain list: 250 rows first paint 8.6–91 ms, scroll frame 0.51–0.58 ms; 1,000 rows 110–155 ms, 2.5–2.9 ms; 2,000 rows 234–312 ms, 7.2–7.6 ms. Scroll frames grew faster than rows (2.8× for 2× rows). A release perf profile of 2,000-row scroll frames put ~47% in replay (almost all in `SelectedDisplayListPaintKindIter` and `PaintSequence::get` binary searches, not drawing), ~36% in pointer hit tests and scrollable lookup walking every row, ~9% in the display-list update.
- After, a plain list (same markup, no `window=`): 250 rows first paint 1.1–1.4 ms (73 ms cold sample), scroll frame 0.24–0.25 ms; 1,000 rows 1.2 ms, 0.22–0.31 ms; 2,000 rows 1.2 ms (23.8 ms cold), 0.23–0.27 ms; 10,000 rows 1.9–2.2 ms (24.5 ms cold), 0.36–0.47 ms. An explicit `window=20 overscan=2` list measured the same within noise (2,000 rows 1.4–1.8 ms, 0.22–0.35 ms).
- Not measured: the iterator seek change alone on a list that stays fully built (the profiling binary may predate it), the launcher and Settings lists, GPU presentation, and the extra settling frame's visual effect.

## 2026-11-07 — Fully built lists after the replay cursor, settled

`windowed_list_profile` with `MESH_PROFILE_UNEVEN=1` (row 5 is 55 px, so the pitch is not uniform and the driver records `FULL`), `--profile profiling`, 1,000 and 2,000 rows, three fresh components per run, steady frames timed after three settle frames. Full build, 1,000 rows: first paint 2.8–3.4 ms (the windowed first frame), settle 146–162 ms, scroll frame 3.6–4.4 ms. 2,000 rows: settle 289–350 ms, scroll frame 8.6–10.0 ms. The same markup with even rows (auto-windowed) at 2,000 rows: settle 1.2–1.9 ms, scroll frame 0.21–0.28 ms. The uneven rows use a `style:height` binding, so their tree is heavier than the even rows' and the 7.2–7.6 ms of the earlier plain full build is not a like-for-like baseline. A perf profile of 2,000-row steady scrolling after `PaintSequenceCursor`: replay 31% (was 47%), with `PaintSequence::get` gone from the profile; pointer-handler and scrollable hit tests 45% (`pointer_event_handler_hit` 24.7%, `find_scrollable_at` 20.5%, `NodeEligibility::local` 11%, `node_transform_effect` 10.5%); retained display-list update 9%. The cursor's isolated gain on a full list was not measured against a binary without it. The launcher, font, icon-theme and inspector lists were not measured.

## 2026-11-07 — Settings builds only the showing page

`settings_hidden_pages_profile` (ignored measurement in `real_surfaces/settings.rs`), `--profile profiling`, the real `@mesh/settings` surface with the Wi-Fi page showing, one binary measured against both markup versions (the module compiles from disk at run time), three runs each. All pages built (the markup before): 333 nodes (245 in six hidden pages), 19 component runtimes, first paint 67.8–72.7 ms, full-rebuild repaint (30 `invalidate_script_state` + paint) median 6.58–6.98 ms, min 5.43–5.92 ms. Active page only: 94 nodes (36 in the shown page, one slot node per hidden page), 4 runtimes, first paint 35.0–38.2 ms, repaint median 2.71–2.95 ms, min 2.13–2.26 ms. Module construction (about 152–161 ms) is unchanged because compilation covers every page. The debug-profile numbers first measured for this change (first paint 510 → 155 ms, repaint 35 → 18 ms) ran about 1.9× to 7× slower than release. Not measured: the cost of opening a page for the first time (its runtime is now created on demand), the other shipped surfaces with hidden content, and live compositor frames.

Page switches, same fixture and binaries, `--profile profiling`, three runs each, first switch to each page (paint ms + further frames' paint ms until the surface stops requesting frames). Active page only: Audio 12.7–15.3, Bluetooth 10.0–11.2, Appearance 27.1–37.7, Device 5.8–6.4, Keyboard 5.1–6.3, Advanced 4.5–5.2, Wi-Fi 4.5–5.8, each followed by 126–146 ms of further frames. All pages built: Audio 11.5–12.5, Bluetooth 5.4–8.0, Appearance 10.2–11.9, Device 5.1–5.5, Keyboard 3.2–4.3, Advanced 4.1–4.9, Wi-Fi 4.0–5.0, with no further frames. The first switch is therefore 0–17 ms slower to paint (Appearance 27–38 ms against 10–12 ms; its page is the largest) and is followed by a ~150 ms run of frames that a temporary trace attributed to the sidebar search input's `border-radius` transition restarting; that run is in the backlog. The wall time those frames span is the transition's 150 ms, not 126–146 ms of CPU per frame.

## 2026-11-07 — Settings surface idles after a full rebuild or page switch

`full_rebuilds_and_page_switches_leave_the_settings_surface_idle`, debug profile, the real Settings surface: before the empty-box fix, `invalidate_script_state` + paint left the surface requesting frames for 15 further frames (5 ms apart) and a page switch for 9; a temporary trace showed the sidebar search input's `border-radius` transition running 18 → 9999 px for its full 150 ms each time. After: zero further frames in both cases. This removes the ~150 ms follow-on frames recorded in the entry above for page switches, and the same frames after any other full rebuild of that surface. Release-equivalent frame counts were not re-measured; the frame counts above are from the debug build but are counted in frames, not time.

## 2026-11-07 — Surface survey: closed popovers are not worth building lazily

`glass_surface_node_survey` (ignored) mounts each glass surface and counts nodes under hidden or closed roots (debug profile, 1,280×800): glass-bar 196 nodes, 139 (71%) hidden, 11 runtimes; glass-widgets 83 / 1; glass-dock 30 / 16 (53%); glass-dashboard 157 / 5; glass-wallpapers 49 / 33; wallpaper-carousel and wallpaper-parallax 12 / 8; profile-switcher 8 / 4; profile-menu 4 / 0; material-workspace 228 / 162 (71%, largest hidden subtree a 28-node picker). In glass-bar the hidden mass is two closed popovers, Calendar (69 nodes) and Control Center (50).

`glass_bar_rebuild_profile` (ignored), `--profile profiling`, one binary, three runs each, 60 `invalidate_script_state` + paint per run. As shipped: 196 nodes, 11 runtimes, first paint 58.2–58.7 ms (322 ms cold), full-rebuild repaint median 5.38–5.60 ms, p90 6.45–7.23 ms. With `<Calendar />` and `<ControlCenter />` removed from the markup (throwaway): 77 nodes, 9 runtimes, first paint 40.2–41.6 ms, median 4.12–4.16 ms, p90 5.13–5.21 ms. Closed popovers therefore cost about 17 ms at first paint and 1.3 ms (about 1.3×) per full rebuild; the component memo already reuses their trees. Building popover content only when first opened would also touch popover promotion and its measure-before-create sizing for that return, so it was not pursued. Settings differed (1.9× to 2.4×) because six large pages, 15 runtimes and their service effects were all live. Not measured: material-workspace, which has the same hidden share (162 of 228 nodes) and a 28-node picker.

## 2026-11-08 — Pruned pointer hit tests on a fully built 2,000-row list

`windowed_list_profile` (ignored, `real_surfaces`-style fixture in `scroll_contract.rs`), `MESH_PROFILE_UNEVEN=1 MESH_PROFILE_UNWINDOWED_ONLY=1`, `cargo test --release`, 2,000 uneven rows built in full in a 120×100 scroller, 20 `TwoFingerScroll` + paint frames per run, one binary with pruning toggled by a temporary environment switch (removed), three runs each in two interleaved passes. Scroll frame, per-run mean: pruned 5.78–7.49 ms; unpruned 7.06–15.60 ms (7.06–8.19 ms without one 15.60 ms first-run outlier). Each frame makes one scroll hit test, so the saving is about 0.5–1.5 ms of a 7–8 ms frame, not the ~45% the earlier profile attributed to both hit tests under real pointer motion. Visited nodes for one hit at 300 rows: 5–14 pruned against about 900. First paint (23–34 ms) and the settle frames (257–343 ms) are unchanged. The remaining scroll cost is the viewport replay. Not measured: pointer-motion frames in a live shell, and the shipped lists.

## 2026-11-08 — Viewport-limited scroll replay on a fully built 2,000-row list

Same fixture and command as the pruned hit-test entry above (`windowed_list_profile`, `MESH_PROFILE_UNEVEN=1 MESH_PROFILE_UNWINDOWED_ONLY=1`, `--release`), pruned hit tests already in place, two passes of three runs. Scroll frame (`TwoFingerScroll` + paint, 20-frame mean): before 5.78–7.49 ms, after 1.17–1.77 ms (about 4–5x). First paint and the settle frames (219–361 ms) are unchanged. Not measured: live pointer-motion frames, GPU raster, or lists with overlapping rows (kept by bounds, not culled).

## 2026-11-08 — Windowing uneven rows

`windowed_list_profile`, `MESH_PROFILE_UNEVEN=1 MESH_PROFILE_UNWINDOWED_ONLY=1`, `--release`, 2,000 rows with row 5 at 55 px, two passes of three runs. Settle (3 frames after first paint): before 219–361 ms, after 1.1–1.8 ms. Scroll frame: before 1.2–1.8 ms (after replay pruning), after 0.21–0.29 ms. First paint 25–27 ms in both. Not measured: the shipped lists, a list with many differently sized rows in the viewport, or scroll jumps when estimates are replaced (not tested).

## 2026-11-11 — Backend host I/O and service-update scan

A read-only scan of every crate and the shipped modules, then fixes for the findings that held up. The frame pipeline was not where the cost was: on `main` before these changes, three `--release` runs of `appearance_frame_cost_profile` gave 0.028–0.040 ms/frame for an unrelated service update, 0.058–0.080 ms paint-only and 2.449–3.337 ms resource-list scroll, and `navigation_hover_profile` gave a 0.763–0.812 ms step p50. The measurable costs were in backend host calls and in providers that poll subprocesses.

Measured, all `cargo test --release`, three runs each:

- **Shared D-Bus call connection.** `mesh.dbus_call` built a thread, a current-thread runtime and an authenticated connection per call; one worker thread now holds a connection per bus and retries once when a cached connection reports an I/O error. `dbus_call_burst_profile` (40 `Echo` calls against a private `dbus-daemon` session bus): 21.343–23.688 ms per-call connections vs 4.771–5.333 ms shared, 4.4–4.9x, gated at 2x. The system bus was not measured.
- **Exec waits on a pidfd.** `run_bounded_command` slept 1 ms between `try_wait` probes; it now polls a pidfd with a 20 ms cancellation check, falling back to the 1 ms probe without one. `short_exec_latency_profile` (200 `true` runs): 562.100–670.724 ms before vs 457.557–474.253 ms after (1.2–1.4x), and a long command no longer wakes a thread 1,000 times a second. Cancellation and deadline latency rise from 1 ms to at most 20 ms.
- **Compiled contract validation.** State, event and method payloads matched named types by re-parsing every field's type string per array row and cloning the base type per item. `compiled_type_validation_profile` (128 rows of a 10-field type, 2,000 iterations): 69.201–77.959 ms declared vs 48.058–49.705 ms compiled, 1.44–1.57x across two runs, gated at 1.25x. The declared path in that comparison already has the per-item clone removed.
- **Font alias map per paint.** The shell rebuilt `reference_aliases_for_module` for every painted surface. `shared_reference_aliases_profile` (one pack, seven roles, 100,000 calls): 127.368–127.637 ms rebuilt vs 1.969–1.999 ms from the registry's per-revision cache (64x); that is about 1.3 µs per paint with one pack, so the absolute gain is small.

Landed without a measurable change on the two frame profiles above (after: 0.027–0.030 ms/frame service update, 0.060–0.062 ms paint-only, 2.521–2.550 ms scroll, 0.760–0.790 ms hover step p50, all inside baseline spread). They remove work those workloads do not exercise or that is below their noise; none is a claimed speedup:

- `changed_dependencies_preserve_matches` returns before the full rule-list comparison in `is_for` when a node's classes and state are unchanged.
- Theme style rules build their `@theme:…` diagnostic selector only when diagnostics are collected.
- A service update computes `json_field_diff` once, and runtimes share the component's cached payload `Arc` instead of each copying the snapshot into its service context.
- `BackendServiceUpdate` no longer clones the event twice before the pending-backend and profile-switch capture checks.
- A pointer move over an unchanged hover path reuses its node ids.
- `mesh.read_file` answers `/proc/` and `/sys/` paths inline rather than through a worker thread and task suspension.
- The `on_stream_line` batch adapter is compiled once per VM, and the D-Bus provider sweep ticks only while calls are pending.

Provider changes, not timed (the gain is process spawns that no longer happen):

- `@mesh/bluetoothctl-bluetooth` polled every 4 s, spawning `bluetoothctl show`, two `devices` listings and one `info` per paired and nearby device. It now subscribes to `org.bluez` signals, re-reads 2 s after one, and otherwise polls every 60 s.
- `@mesh/power-profiles-daemon` polled two `powerprofilesctl` spawns every 5 s; it now refreshes on `net.hadess.PowerProfiles` signals with a 60 s poll.
- `@mesh/mpris-media` stamped `updated_at` on every 2 s sample, so each poll published a new state. A sample within 1.5 s of the extrapolated position keeps the previous `position`/`updated_at`, and the poll slows to 10 s while nothing plays.
- `live_bluetooth_idles_on_bluez_signals` and `live_power_profiles_idle_on_daemon_signals` (ignored, need the daemons) confirm both providers start, subscribe and settle on the 60 s interval. The signal-to-refresh path was not exercised live.

Checked and dropped: a TTL on icon file-freshness probes. `9b5a2abe` removed exactly that cache after measuring direct `metadata` probes as faster.

## 2026-11-11 — Settings providers follow host events instead of polling

Follow-up to the scan entry above. Five Settings providers ran subprocesses for the whole session, whether or not Settings was open. They now re-read when the host reports a change and otherwise poll every 60 s. Each falls back to its original interval when its event source is unavailable:

| Provider | Before | After |
| --- | --- | --- |
| `@mesh/hyprland-display` | `hyprctl monitors -j` + `hyprsunset temperature` every 3 s | Hyprland `.socket2.sock` monitor add/remove, focused-monitor and config-reload events, 300 ms after the event |
| `@mesh/hyprland-input` | six `hyprctl getoption` every 5 s | `configreloaded` on the same socket |
| `@mesh/wpctl-audio-devices` | `wpctl status` + one `get-volume` per stream every 3 s | PipeWire Node/Metadata invalidations (`pipewire.observe`), 250 ms coalescing |
| `@mesh/nmcli-network-details` | five `nmcli` every 10 s | NetworkManager signals, 1.5 s after a change; strength/last-seen-only updates keep the 10 s cadence |
| `@mesh/timedatectl-time` | `timedatectl show` every 10 s | `org.freedesktop.timedate1` signals |

`@mesh/device-info` re-read about ten identity probes every 30 s; it now re-reads only `/proc/uptime` there and runs the full set every tenth minute.

Together with the Bluetooth and power-profile changes above, an idle session drops from roughly 3–6 process spawns per second to about one `cat` per 30 s plus 60 s safety polls. Spawn counts are read from the code, not counted. `live_settings_providers_idle_on_host_events` (ignored; run in a Hyprland session with PipeWire, NetworkManager and timedated) confirms each provider subscribes, publishes `available = true` and settles on the 60 s poll. Delivery of a real change event was not exercised, because triggering one would change the live desktop.

## 2026-11-11 — Service observation summary checked by fingerprint

After every painted component frame the shell rebuilt `service_observation_summary`: it cloned each runtime's tracked-field and event-subscription maps, then built and sorted three vectors, only to find them equal to the stored summary. Components now report `service_observation_token`, an allocation-free, order-independent sum of per-item hashes over exactly the data the summary is built from (services with tracked fields, subscribed events, declared services). The shell rebuilds and compares the summary only when the token differs from the one recorded at that component's last check.

A revision counter was rejected before implementation: expression, effect and callback evaluation take and restore the tracked map on nearly every interactive frame, so a mutation counter would almost never stay still.

`service_observation_token_profile` (ignored, `--release`, real Settings Appearance surface with 11 runtimes, 10,000 calls, three runs): summary 46.09–46.13 ms, token 10.16–10.17 ms, 4.5x. That is about 4.6 µs to 1.0 µs per painted Settings frame, plus the skipped summary comparison. `service_observation_token_follows_the_summary` checks that the token is stable while nothing changes and moves when the summary does.

## 2026-11-11 — One `wl_buffer` per exported GPU target

The scene worker renders into at most three dmabuf targets per surface. The ring nevertheless created a new `zwp_linux_buffer_params_v1` and `wl_buffer` for every presented frame, and destroyed the previous one for that slot. That costs fd duplication and transfer on every frame, plus a dmabuf import in the compositor for each new buffer object. Exports now carry a process-unique `target` id, and the ring re-attaches the existing buffer when the same target comes back released. The worker exports a target only after the compositor released it, so the reused buffer is never busy. A new target or a resize still imports.

Not timed: `scene_pipelining_profile` is paced by frame callbacks on the client side and cannot see compositor import time. Correctness was checked live on Hyprland: `MESH_REQUIRE_GPU=1 cargo test -p mesh-core-presentation --features gpu --test live_compositor_matrix` passes, including six presented scene frames across the three targets and `scene_frame_in_flight_survives_hide_resize_and_destroy`.


## 2026-11-14 — LSP semantic-token coordinates from a line index

Audit S16-PERF-23: `TokenBuilder::push` converted each token offset with
`offset_to_position`, which scans the document from its start, so a full
semantic-token request was quadratic in document size. `util::LineIndex` records
line starts once per request; a position is a binary search plus a UTF-16 count
within the offset's line. `line_index_matches_offset_to_position_at_every_byte`
checks parity at every byte of a mixed ASCII/accented/emoji/tab source,
including past the end.

`semantic_tokens_release_benchmark` (ignored, `--release`, synthetic `.mesh`
with a script and N rows of `<box class visible="{…}"><text>{…}</text></box>`,
5 runs, min–max):

| Rows (bytes) | Before | After |
| --- | --- | --- |
| 250 (17 KB) | 28.5–29.7 ms | 0.26–0.38 ms |
| 1,000 (70 KB) | 459–461 ms | 1.05–1.33 ms |
| 4,000 (283 KB) | 7,393–7,413 ms | 4.59–5.91 ms |

Before was measured by restoring the old call in the same tree. Other
`offset_to_position` callers convert a handful of offsets per request and are
unchanged.

## 2026-11-21 — Refresh the on-disk LSP registry after saves

Area: developer tools. Initialization and saves load the canonical registry on
a blocking worker. Opening and editing a document use the current registry.

**Measured.** Debug without debug info, three interleaved pairs over stdio,
two CPU cores and two Rayon workers. Each run initialized the shipped workspace,
opened `volume-widget/src/main.mesh`, sent 20 full-text unsaved edits, waited for
versioned diagnostics and shut down. Excluding initialization, wall time was
8.321–9.117 s before and 0.127–0.160 s after. Process CPU time was
8.856–9.524 s before and 0.136–0.149 s after. Registry refreshes after
initialization were 21 before and zero after. The
`unsaved_document_updates_keep_the_authoring_snapshot` test checks the work
boundary without a timing threshold.

## 2026-11-22 — Liquid Glass Settings volume drag

Area: Settings Audio and Liquid Glass. The thumb uses fixed geometry and a
tinted pressed fill. Pointer motion previews the slider position locally and
release applies the output volume.

**Measured.** Debug shell in Hyprland at 1×, one 920×700 Settings surface,
eight alternating 185 px pointer moves per run and three runs per variant.
Run medians for the first screencopy showing the fill move were
288–303 ms before, 244–321 ms with the thumb change alone, and 85–88 ms
with release-only audio updates and the fixed thumb. This includes screencopy
latency. The measurement used a live pointer replay outside the test suite.

## 2026-11-26 — Text-only translation hits

Luau `t()` passes a borrowed catalog string directly to the VM for plain
labels and builds a localized diagnostic record on an absent key. Compiled
template lookups use the borrowed module translator before constructing a
diagnostic record. Both paths preserve the resolved label and the visible
missing-key marker.

**Measured.** Release, AMD Ryzen 7 7840HS, `settings_translation_hit_workload`.
Each sample runs 1,500 batches of 160 distinct plain labels from the shipped
Slovak Settings catalog (240,000 successful lookups). Four runs each recorded
five alternating before/after pairs after one warm-up pair. Times below are
ranges of run medians.

| Lookup path | Before | After | Speedup |
| --- | --- | --- | --- |
| Luau calling the i18n library | 93.11–95.16 ms | 70.89–73.05 ms | 1.28–1.32× |
| Compiled-template translation store | 64.51–66.43 ms | 19.03–19.51 ms | 3.37–3.49× |

The first implementation measured 1.23× on the Luau path and missed the
1.25× gate. Plain lookups gained the remaining margin by skipping the
entry-locale lookup and reusing an empty argument map. Both
`luau_translation_hit_speedup` and `template_translation_hit_speedup` passed
the 1.25× gate in all four final runs. Locale and scripting release library
suites passed 33 and 412 tests.

## 2026-11-26 — Share template loop locals

Heaptrack on an exploratory release Glass launch attributed 89.75 MB at
peak to JSON tree clones. The largest stacks passed through loop-local
capture during hidden-surface prewarm. Each rendered iteration now shares
one immutable locals snapshot across binding evaluation and retained
nodes. A fixed-shape keyed refresh shares the new snapshot among the
changed item's bindings and updates the index once per item. Handler
binding copies the referenced locals.

**Measured.** Release CLI on a Ryzen 7 7840HS, Hyprland 0.56.2, one
2880 × 1800 output. Three interleaved pairs per workload used fresh shell
processes with a private configuration, state directory, and IPC socket.
Memory is process RSS from `/proc/<pid>/smaps_rollup`, in MiB.

| Workload | Before | After |
| --- | ---: | ---: |
| Single nested-list surface, settled, CPU/SHM | 143.4–143.5 | 87.6–87.9 |
| Glass, eight seconds after IPC startup, GPU | 430.2–573.0 | 439.3–505.9 |
| Glass, after five Settings and dashboard open/close cycles, GPU | 513.3–624.6 | 461.0–521.7 |

The nested fixture renders 16 groups of 12 keyed rows, eight text nodes
with three bound attributes per row, and six string payload fields per
item. Its private anonymous PSS was 102.9–103.0 MiB before and
47.2–47.5 MiB after. The Glass replay used the same saved Glass profile
with the Tapedeck theme and 3000 × 2002 wallpaper in every run. Each show
was held for 0.8 s, followed by a 0.45 s hide interval, with a final
four-second settling window. Finished RSS fell by 4.9–158.7 MiB in the
individual pairs. Frontend and provider initialization timeouts varied
between Glass runs, so the workload gives a range for the live session.
The reported 1.1 GB peak remains unverified.

`keyed_list_handler_write_during_input_patches_and_rebinds_item_handlers`
now gates snapshot sharing on initial render and after an item update.
It also checks that a refreshed handler receives the new item value.
The release build and 52 focused tests passed, covering keyed lists with
retained verification and the shipped Glass surface suite.

## 2026-11-26 — Reclaim idle heap pages

An exploratory Glass run with 20 rounds of Settings, dashboard, wallpaper
picker and radial launcher open/close cycles settled at 665.5 MiB RSS. A
separate six-round diagnostic asked glibc to trim after the panels closed
and RSS dropped from 593.1 to 520.9 MiB in the same process. The diagnostic
call took 13.7 ms.

On glibc, startup, prewarm, and committed surface visibility changes now
schedule a heap trim on a blocking worker. A two-second delay coalesces
visibility changes and the shell waits for an idle turn with at least
50 ms of scheduler slack before submitting the work.

**Measured.** Release CLI on the Ryzen 7 7840HS, Hyprland 0.56.2, one
2880 × 1800 output, GPU presentation. Three interleaved pairs used the
saved Glass profile and wallpaper from the template-locals measurement.
Each run started with eight seconds of idle time and then four rounds
of opening and closing Settings, dashboard, wallpaper picker and radial
launcher. Each show lasted 0.8 s with a 0.45 s hide interval. RSS below is
from `/proc/<pid>/smaps_rollup` in MiB.

| Sample | Before | After |
| --- | ---: | ---: |
| Startup idle | 429.7–500.0 | 414.7–482.9 |
| At the end of the final hide interval | 551.9–648.5 | 558.3–632.9 |
| Four seconds later | 551.9–648.5 | 523.1–591.5 |
| RSS returned during those four seconds | -0.02–0.00 | 35.16–42.35 |

Provider and component startup varied, so the same-process post-close
comparison isolates the observable reclamation. Each updated run logged
two successful trims, one at startup and one after the panel burst.
Worker calls took 2.3–7.0 ms. These measurements cover settled RSS.
The 1.1 GB report remains unverified. A separate exploratory profile
switch was rejected by the fixture's recorder capability approval.

The GPU-enabled release CLI built successfully. Eleven release scheduler
tests passed. Live replay verification checked the number of trim passes
and the reduction within each updated run.

## 2026-11-26 — Reuse decoded wallpaper pixels

An unfiltered, square-cornered wallpaper can draw directly from the decoded
image when the draw aligns with the output pixel grid and neither source
dimension exceeds its output dimension by more than 20%. The direct draw uses
the existing centered cover fit and mipmap sampling. Effects, scaled or
fractionally translated draws, and oversized sources use the prepared path.
The per-axis allowance bounds the nominal mipmapped upload size relative to
the output-sized CPU raster and texture it replaces.

**Measured.** Ryzen 7 7840HS, Hyprland 0.56.2, release CLI with the earlier
template and allocator changes. The fixture mounted the shipped Glass wallpaper
as the sole surface, with a 3000 × 2002 JPEG on one 2880 × 1800 output.
Three fresh interleaved pairs per renderer used private config, state and IPC.
RSS was sampled from `/proc/<pid>/smaps_rollup` after twelve seconds.

| Renderer | Before RSS (MiB) | After RSS (MiB) | Paired RSS reduction (MiB) |
| --- | ---: | ---: | ---: |
| GPU | 212.21–212.41 | 193.39–193.67 | 18.70–18.92 |
| CPU/SHM | 148.87–149.21 | 129.14–129.30 | 19.71–19.96 |

Separate GPU heaptrack captures showed the 19.8 MiB output raster on the
old path and its removal on the direct path. The source image and mipmaps
were present in both captures. These are static-wallpaper process
measurements.

`plain_wallpaper_reuses_source_pixels_and_preserves_cover_fit` gates the
empty prepared cache and compares translucent crop, minification and
magnification pixels to the old prepared path with a one-level tolerance.
It also checks fallback for oversized sources and transformed draws. Ten
release backdrop tests and the existing `glass_raster_profile` gate passed.

## 2026-11-26 — Promoted popup input, keyed lifetime and backend ingress

Promoted popup input uses retained geometry and translates incoming points.
Authored events retain popup-local positions and bounds. In the release
`popup_input_preparation_profile`, six paired samples of 500 pointer preparations
against a 2,113-node popup took 974–1,285 ms with subtree copying and
80–90 µs with coordinate translation. This measures input preparation only,
outside hit testing, Luau dispatch and painting.

Keyed structural reconciliation unmounts removed instances in child-first
order and drops their tasks, caches and interned keys. The release
`keyed_component_churn_retires_runtimes_memos_and_tasks` gate ran 128
insert/remove rounds with eight new keys per round, taking 0.98–1.09 s in
three runs. After each removal the surface held one runtime and interned key,
with zero child memo entries or deadlines. The previous lifecycle retained
the removed contexts. Counts measure live objects, independent of allocator RSS.

Backend bridges reserve space at the final shell inbox and replace adjacent
snapshots for one provider incarnation in place. Ordered messages keep their
position and wait for capacity. Frontend observers share the normalized
payload in both service proxies and script state. In release, three paused
consumer runs of `backend_ingress_coalesces_paused_snapshot_bursts_and_backpressures_results`
held one queued snapshot per 1k, 10k and 100k update burst, versus one queued
message per update in the former bridge. Send times for the three sizes were
0.48–0.52 ms, 3.98–8.35 ms and 39.40–54.15 ms. The same gate filled all 256
ordered slots, proved the next result waited, then checked delivery order
after draining. This fixture measures queue occupancy and send time, without
isolating RSS or input-to-presentation latency.

## 2026-11-26 — Restore retained Appearance scrolling

Opacity groups and hidden subtrees in the redesigned settings content had
blocked retained scroll scopes. Replay now handles isolated groups in content
coordinates, keeps their command spans balanced and admits uniform gradients
beneath the viewport. An eligible raster shift keeps viewport damage out of
the full-repaint heuristic, while presentation still receives the full
moved rectangle. Sampled or varying backdrops keep ordinary replay.

Three alternating release pairs of `d9_settings_scroll_frame_gate` opened
Appearance with the expanded resource lists on a 920 × 900 fixture at scale
1. Each sample drove 60 touchpad frames and 30 momentum frames at 16 ms.
The earlier binary shifted zero frames and measured 3.91–4.66 ms p50 and
4.94–5.60 ms p90. The candidate shifted 59 of 60 finger frames and 21
momentum frames on each run, with 1.02–1.27 ms p50 and 1.44–1.60 ms p90.
`settings_scroll_shifted_fraction` exceeded its 90% floor. The pixel-parity
fixture compared the retained result with a full CPU paint.
The Liquid Glass variant also ran; its varying backdrop kept ordinary replay.

## 2026-11-27 — Scope scene-cache admission to each target

Each parent and promoted surface now owns its paint resource consumer.
Scene admission checks that consumer's pending work, and completion repaints
the requesting target. The renderer regression verifies independent
admission, invalidation and pixel parity across two consumers.

Three release runs of `dock_scene_cache_while_settings_loads_wallpaper_previews`
drove 30 hover frames of the 1920 × 180 Liquid Glass dock with ten pinned
tiles while a 920 × 900 Settings fixture had three PNG preview rasters pending.
Each mode started with an empty scene cache and a separate set of previews.
The global check recorded 1,620 node pictures and reused zero on each run.
Target-scoped admission recorded 1,358–1,418 and reused 202–262. Total CPU
workload time ranged 141–173 ms for the global check and 150–186 ms for scoped
admission. The ranges overlap and the separate preview files introduce
variance, so these samples establish cache reuse during loading. Compositor
latency remains unmeasured.

Release `resource_completion_fanout_profile` used 32 consumers, eight loads
shared by two consumers per batch, and 1,000 batches. Three alternating pairs
measured 1.10–1.56 ms without pending counts and 1.05–1.12 ms with counts.
Each mode produced exactly 2,000 repaints. This is subscription and
completion overhead during loading. Unchanged idle-frame overhead remains
open.

## 2026-12-03 — Shade the bezel of image-backed glass

Release CPU raster on AMD Ryzen 7 7840HS, thin LTO, one codegen unit.
`glass_raster_profile` compared the corrected full reference lens with
a direct source draw in the flat interior and a complementary clipped lens
draw at the bezel. Three alternating-order pairs of ten warm frames, rounded
glass with dispersion, prepared blur and no grain, measured:

| Surface | Full lens, ms/frame | Split draw, ms/frame |
| --- | ---: | ---: |
| 180×40 pill | 1.377–1.396 | 1.085–1.110 |
| 360×240 card | 15.567–16.463 | 6.735–7.107 |
| 1920×1080 | 366.396–378.581 | 40.978–41.784 |

The unrefracted wallpaper gate passed at 1080p and 4K. The reference pixel
comparison passed. These timings cover warm CPU raster. GPU frame cost and
compositor presentation latency remain unmeasured.

## 2026-12-03 — Route glass draws by visible GPU interior

Release `gpu_glass_raster_profile`, headless EGL on NVIDIA GeForce RTX 4060
Laptop GPU, prepared 1920×1080 backdrop at 6px blur, rounded lens with
dispersion and no grain. Five alternating pairs of 50 warm draws per size,
flush after each frame and synchronise before and after each batch.
Ranges are elapsed milliseconds per 50 frames, including submission.

| Lens box | Full lens | Split interior |
| --- | ---: | ---: |
| 180×40 | 0.598–0.642 | 0.884–1.685 |
| 360×240 | 0.635–0.740 | 0.916–1.054 |
| 640×480 | 0.869–0.950 | 0.968–1.565 |
| 960×720 | 1.573–1.681 | 1.051–1.181 |
| 1280×720 | 2.024–2.195 | 1.154–1.812 |
| 1920×1080 | 4.375–4.527 | 1.782–1.876 |

The GPU and scene-recording paths use the full lens for small draws.
Splitting requires at least 524,288 visible flat-interior pixels on those
paths. This threshold lies between the measured 640×480 and 960×720
interiors. CPU raster keeps the split at small sizes. Fractional-origin
GPU readbacks matched the reference within one channel level. Threshold
portability and end-to-end compositor timing remain unmeasured.

## 2026-12-03 — Validate glass routing on Radeon and the production GPU workload

Same release glass harness and five pairs of 50 frames, headless Mesa EGL
on Radeon 780M. Full lens versus split interior, milliseconds per batch:

| Lens box | Full lens | Split interior |
| --- | ---: | ---: |
| 180×40 | 0.803–0.912 | 0.913–1.341 |
| 360×240 | 1.750–4.323 | 1.478–1.736 |
| 640×480 | 4.441–6.596 | 2.676–3.407 |
| 960×720 | 5.839–11.669 | 3.751–5.955 |
| 1280×720 | 5.836–7.646 | 3.719–5.047 |
| 1920×1080 | 8.710–11.263 | 5.690–7.098 |

The portable threshold favors the single pass on intermediate boxes where
the two devices disagree. The release production visual and frame-cost gates
passed on both DRM devices. At 1840×1800 with 840×260 logical damage, the
frosted-panel gate measured 1.795–1.965 ms/frame on RTX 4060 and 2.664–2.856
ms/frame on Radeon 780M against its 12 ms budget, with zero warm GLES bitmap
transfers. These are offscreen worker/presentation workloads.

## 2026-12-03 — Bypass zero-displacement dispersion

Release CPU raster on Ryzen 7 7840HS, 360×240 rounded rectangle, prepared
blurred wallpaper, 20px depth, zero edge, 4px dispersion, no grain. Three
alternating pairs of 20 warm draws in `zero_displacement_dispersion_profile`
took 40.168–40.361 ms with the split lens and 4.500–4.581 ms using the source
shader. Output matches a plain source draw exactly. Native sampling rounds
within one channel level of the runtime lens, as for unrefracted wallpaper.
The GPU-feature debug suite passed 420 tests, 28 ignored.

## 2026-12-03 — Reuse linked SVG rasters across independent paints

Release, Ryzen 7 7840HS, production icon entry point, one 16×16 SVG referencing
a 16×16 PNG by an XML-escaped name. After warming the first icon, 32 independent
paints with completion draining scheduled 16–16 extra raster jobs on the
one-shot handoff and 0–0 with dependency-aware cache admission, across three
processes each. The fixture then atomically replaces the PNG and checks the new
pixels. Gate: `linked_svg_reuses_ready_pixels_until_the_image_changes`.

The worker records the local paths requested by usvg, including missing images.
Dependency metadata and pixels share the existing entry and byte limits.

## 2026-12-03 — Shade grain separately in flat glass interiors

Release Ryzen 7 7840HS CPU raster, prepared 1920×1080 wallpaper with 6px
blur, 20px depth, 10px bezel, dispersion 4 and grain 0.18. Three alternating
pairs of five warm frames in `grain_interior_profile`, milliseconds per batch:

| Lens box | Full lens | Grain-only interior |
| --- | ---: | ---: |
| 180×40 | 8.337–9.029 | 6.086–6.745 |
| 360×240 | 95.327–103.489 | 30.771–31.735 |
| 1280×720 | 1020.913–1105.494 | 203.430–222.623 |

At 360×240 with a zero-width bezel, the full lens took 83.292–85.057 ms
and the single grain shader took 14.606–14.797 ms. Fractional-origin
comparisons on translucent input passed the one-channel-level pixel gate.

Release `gpu_glass_grain_profile`, five alternating pairs of 50 warm offscreen
frames, 40px depth, 30px bezel, dispersion 4, grain 0.18, 1920×1080 lens:
5.070–5.162 ms full versus 1.807–1.926 ms split on RTX 4060 Laptop;
9.354–13.145 versus 7.406–8.873 ms on Radeon 780M. At 360×240 the RTX took
0.642–0.760 ms full versus 0.950–1.034 ms split. GPU draws retain the existing
524,288-visible-interior-pixel split threshold. The production release GPU
workload gates passed. These measurements exclude compositor/display latency.

## 2026-12-03 — Share layer replay across nearby damage rectangles

Release `opacity_group_multi_rect_profile`, 512×512 surface, 256 rounded
translucent boxes in a 0.7-opacity group, 20 warm frames per sample. Three
alternating pairs with two 12×12 clips at a 16px diagonal stride took
1.038–1.050 ms on Ryzen 7 7840HS for repeated replay and 0.565–0.579 ms
under one Skia region clip. RTX 4060 Laptop took 3.966–5.808 versus
3.303–5.257 ms; Radeon 780M took 2.496–6.511 versus 2.523–3.162 ms. GPU
ranges overlap. Readbacks passed the one-level channel tolerance on both.
The production release GPU frame-cost and visual gates passed.

An unconditional shared replay regressed sparse CPU damage. For two 12×12
clips at a 256px stride, separate draws took 1.545–1.722 ms and a shared
clip took 14.549–18.499 ms. For 16 clips at a 32px stride, timings were
9.845–11.357 versus 39.658–45.256 ms. Group offscreens cover the bounding
box. The painter therefore shares a replay only for disjoint clips whose
bounding box covers at most four times their combined area. Overlapping clip
requests preserve their existing order.

## 2026-12-03 — Keep wallpaper-backed lens damage local

A lens sampling a prepared wallpaper has no in-surface blur input. A straight
edge or interior repaint therefore keeps its own damage. A clip touching a
rounded corner replays the lens box to preserve Skia's full-shape coverage.
The raster regression compares all four corners and a straight edge against
full frames at output scales 0.75, 1, 1.25, 1.5 and 2. All match exactly.

Release `wallpaper_lens_damage_profile`, Ryzen 7 7840HS, 160×96 surface,
152×88 rounded lens at (4,4), 6px blur, 20px depth, 8px bezel, dispersion 3,
grain 0.05. Three alternating pairs of 20 warm CPU repaints at (77,6)
took 56.478–70.150 ms at the previous 15,360-pixel extent and 1.228–1.497 ms
at the requested 154-pixel extent. The 421 active release renderer tests
and three GPU workload gates passed.

Rejected full-shape picture coverage for every lens draw. In the 180×40
five-frame release CPU grain workload it took 11.460–13.503 ms versus
5.840–6.028 ms with native coverage. Expanding only to an arc's bounding
square passed at scale 1 but left two differing pixels at scale 2, so the
shipped damage rule replays the complete visible lens on corner hits.

## 2026-12-03 — Keep large background images and their mipmaps resident

The production painter and bitmap icon resizer now share immutable decoded
images in a 96 MiB cache. Downscaling upgrades a cached image with its mipmaps.
Previously the 32 MiB decode cache and the separate 64 MiB painter cache
could both reject the same valid source. One cold copy establishes Skia
ownership. The scene worker budgets all mip levels in its 96 MiB asset
allowance and leaves allocation to Ganesh.

Release, Ryzen 7 7840HS, 4096×3584 RGBA PNG painted into 16×16, three runs
of six independent warm background paints. The old path missed 6/6 frames
and took 1.470–1.535 s including recovery. The shared cache missed 0/6 and
took 0.135–0.196 ms. The production test also replaces the source and checks
the new color. All eight production asset tests passed.

Release GPU gate `large_mipmapped_image_keeps_its_gpu_upload`, same source
dimensions drawn to an offscreen 64×64 target, one warmup then six completed
frames per sample, three samples per device. The 64 MiB Ganesh allowance
caused 78 GLES transfers per sample on both devices. At 96 MiB each had zero.
The six draws took 84.851–99.060 ms versus 0.293–0.382 ms on the RTX 4060
Laptop and 57.120–63.144 ms versus 0.775–1.037 ms on the Radeon 780M.
The 421 active release renderer tests and three production GPU workload
gates passed with system EGL device selection.

## 2026-12-03 — Crop compositor glass bands in their original coordinates

Rounded panels extending past the top or left edge lost parts of their blur
because clipping moved the corner centers. Both region builders now clip the
original shape, evaluate only visible rows, and emit the straight middle as
one band. The regression compares every pixel of translated 32×32 panels
against the original mask for four offsets and mixed round/scoop corners.
The old implementation first disagreed at (1,0) for a nine-pixel left shift.

Release on Ryzen 7 7840HS, 100 tree region builds for a 600×100,000 panel,
24px rounded corners and a 600×1080 visible viewport. Three samples of
`clipped_compositor_blur_band_cost` took 65.117–67.677 ms before and
0.146–0.184 ms after. All 422 active release renderer tests passed.

## 2026-12-03 — Reuse a deterministic grain texture across glass shaders

The sinusoidal noise in the lens and compositor rim produced different grain
on CPU and GPU. On a 128×96 gray pane at 25% grain, 11,555 pixels on the RTX
4060 Laptop and 11,364 on the Radeon 780M differed from CPU by more than one
8-bit channel level at the origin. Both had a worst difference of 63.
A 256×256 premultiplied RGBA tile (256 KiB) encodes both the shade and its
coverage. The lens, flat interior and rim shaders sample the same texel. At
integer pixel translations, the compositor rim paints its interior directly
with the repeating texture. The `glass_grain_matches_gpu_at_output_coordinates`
gate found no differences above one level on either adapter at (0,0),
(3072,1290) and (−315,−512). The split rim and full shader also matched within
one level on a translucent colored backdrop with fractional and uneven corners.

Release `glass_grain_draw_cost` on Ryzen 7 7840HS, 14px rounded corners, 20px
edge, 18% grain. Three alternating old/new processes per adapter, each with
one warm-up and three timed batches. GPU batches submit and wait once after
50 draws to one offscreen target. Times are milliseconds per batch.

| Batch | Sinusoidal grain | Packed tile and direct interior |
| --- | ---: | ---: |
| Five CPU draws, 360×240, RTX run | 48.908–71.978 | 7.608–7.909 |
| Five CPU draws, 360×240, Radeon run | 49.273–131.911 | 12.375–22.495 |
| 50 RTX draws, 1920×1080 | 2.464–3.076 | 1.629–2.630 |
| 50 Radeon draws, 1920×1080 | 14.786–18.470 | 10.407–12.149 |

Two intermediate candidates retained full-pane shader evaluation. An integer
permutation reached one-level parity on RTX but took 59.4–59.8 ms on CPU and
3.223–3.264 ms on RTX per batch. A 64 KiB alpha tile reached parity on both
adapters but took 52.43–57.78 ms on CPU in the RTX run, 2.568–2.639 ms on RTX
and 15.655–19.521 ms on Radeon. Neither candidate shipped.

## 2026-12-03 — Reuse the blurred pixels beneath a static software pane

The software surface keeps the input bytes across Skia's reverse filter bounds
and the resulting premultiplied pixels across the pane. Reuse requires an exact
row-by-row input match, matching geometry and blur radius, and a fully covered
pane on the root raster device. The result includes the rounded, antialiased
edge. A surface can retain eight entries within 8 MiB, under a 64 MiB process
budget. The GPU and recorded scene paths keep their native backdrop filter.
After successive changes at the same pane the raster cache retries capture
every eight paints. Every miss still evaluates the filter on the current input.

Release on Ryzen 7 7840HS, `in_surface_backdrop_workload_profile`, 480×320
software surface, real text behind an 8px blur. Five paired runs of 200 frames
per condition. Both modes use the shell's disjoint device damage and batched
paint entry point. The earlier profiling loop could replay overlapping logical
rectangles separately and overstated the benefit for a scrolling panel.

| 200 frames | Reuse off (ms) | Reuse on (ms) | Hits / misses including first paint |
| --- | ---: | ---: | ---: |
| Hovering chip in 300×200 static frosted panel | 129.105–132.623 | 63.384–67.498 | 200 / 1 |
| Text scrolling beneath 480×48 header | 130.658–135.684 | 130.520–138.635 | 0 / 201 |
| Text scrolling beneath 300×200 panel | 128.116–135.018 | 128.842–134.931 | 0 / 201 |

The panel retained 548,096 bytes and the header 215,040. The static-pane gate
requires the reused run to take less than 80% of the uncached time. Pixel tests
compare cached and fresh draws after a change just outside a translucent rounded
pane, a radius change and a stable repeat. Separate checks cover local byte
eviction and bypass while an external offscreen layer is open.

## 2026-12-03 — Sample native-size unblurred glass from the wallpaper

An unblurred lens can reuse an existing wallpaper image when its dimensions
match the output and its pixels are opaque or already premultiplied. A source
format with no alpha channel carries that fact through decode. For straight
RGBA, the renderer checks opacity once at first native-size use. Translucent
straight-alpha sources retain their premultiplied preparation so fractional
refraction interpolates the same colors as before.

Release on Ryzen 7 7840HS, `native_wallpaper_preparation_cost`, one 3840×2160
mipmapped raster held throughout five zero-blur preparations, clearing the
prepared cache between calls. Three process starts per build. Preparation
took 3.632–53.836 ms before and 1.187–39.182 µs after. Additional cached
raster bytes went from 33,177,600 to zero. This measures preparation of a
resident source and excludes disk decode.

The pixel gate renders a rounded lens with fractional offsets, dispersion
and grain against the original output-sized raster. RGB, fully opaque RGBA
and translucent RGBA PNGs matched within one channel level on CPU, RTX 4060
Laptop and Radeon 780M. All 431 active release renderer tests passed.

## 2026-12-03 — Evaluate glass refraction directly in the pane plane

The lens shader now evaluates the squircle height using two square roots.
Its slope reuses that height, and Snell's law at refractive index 1.5 gives
the displaced sample directly in two dimensions. The reference shader still
uses the original three-dimensional normal and refracted ray.

Release `glass_raster_profile` on Ryzen 7 7840HS, 10 warmed CPU draws per
sample, three alternating reference and production batches. A 360×240 lens
with 25px corners, depth 40, bezel 30 and dispersion 4 over a prepared
1920×1080 wallpaper took 69.704–70.919 ms before and 65.645–65.778 ms after.
At 1920×1080 the ranges were 416.220–430.991 and 406.200–415.744 ms.
Both runs passed the existing wallpaper raster gate.

Release `gpu_glass_raster_profile`, 50 draws per sample with one submission
per draw and a final wait. Three alternating old/new processes per GPU,
five timed samples per process. For the 1920×1080 split lens, RTX 4060
Laptop took 1.754–2.022 ms before and 1.724–1.838 ms after. Radeon 780M
took 5.094–7.819 and 5.425–7.657 ms. The GPU ranges overlap.
Sharp stripe fixtures, including a 7×7 pane and a 1px bevel at 48px depth,
matched the original shader within one channel level on CPU and both GPUs.
The existing translucent reference fixture remained exact. All 432 active
release renderer tests passed.

## 2026-12-03 — Reuse a glass rim along straight edges on software targets

An integer-aligned grain-free rim uses the complete shader on first encounter.
A second draw can retain the corners and stretch a single sample across each
straight edge. A short axis keeps its original extent, including on pill-shaped
panes. The float raster preserves coverage until composition with the actual
background. The bounded cache holds 64 keys and up to 2 MiB per painter thread.
Transforms, fractional coordinates and unreadable targets use the shader.
The initial 8-bit mask differed by one channel level on a translucent backdrop
and was discarded. Float tiles match the direct shader byte for byte in the
asymmetric-corner, partial-clip, negative-origin and small-pane tests.

Release on Ryzen 7 7840HS, `glass_rim_mask_cost`, 40 draws with a 20px edge,
integer positions and width cycling by two pixels. Three runs with three
alternating timed samples each, after warm-up. Times are milliseconds per batch.

| Size and visible clip | Uncached shader | Reused rim |
| --- | ---: | ---: |
| 180×40, 9px corners, full | 9.510–10.593 | 0.714–0.871 |
| 180×40, pill, full | 11.842–13.043 | 0.839–0.894 |
| 360×240, 14px corners, full | 28.361–30.151 | 1.805–1.880 |
| 1920×1080, 25px corners, full | 134.369–145.730 | 8.108–9.763 |
| 1920×1080, 25px corners, 16×16 damage at (2,2) | 1.156–1.212 | 0.134–0.154 |

All 433 active release renderer tests, 440 combined-feature debug tests, and
the three GPU workload gates passed.

## 2026-12-03 — Apply leaf opacity to a single solid fill

The retained painter now folds opacity into the background alpha for a childless
solid fill. Borders, shadows, text, gradients, filters, blend modes, materials,
named sources and scrollbars keep their existing compositing semantics. Full and
sparse builds share the lowering. A retained tree matches fresh commands across
opacity edits, child insertion/removal and border transitions.

Release Ryzen 7 7840HS, `leaf_fill_opacity_cost`, 512×512 CPU raster, 256
30×30 tiles at opacity 0.625 with a translucent fill, 30 full replays per
sample. Three alternating old/new processes with three warmed samples each.
The display list went from 256 compositing layers to zero. Square tiles took
18.092–36.047 ms before and 5.263–17.696 ms after (medians 21.692 and
7.165 ms). Tiles with 7px corners took 42.291–69.267 ms before and
28.961–73.533 ms after (medians 45.531 and 36.005 ms).

The direct fill and an isolated reference differed by at most two channel
levels at scales 1, 1.5 and 2 on CPU, RTX 4060 Laptop and Radeon 780M.
The release suite passed 435 active tests and the combined-feature debug suite
passed 442. The three GPU workload gates and the dual-adapter
`gpu_frame_cost_workload` passed.

## 2026-12-03 — Preserve the index below clean paint branches

A local subtree rebuild previously dropped ten untouched descendants from the
19-node regression tree. Their public paint bounds and generations disappeared
even though their commands remained visible. Local rebuilds now merge their
changed paths and remove unreachable descendants using the previous direct-child
coverage index. Layout damage includes removed scroll viewports and preserves
the pixels of a retained owner in an untouched branch. Regression coverage
compares the complete key set with a fresh build after opacity edits, hiding,
showing, moving off/on screen, and removing children and parents.

Release Ryzen 7 7840HS, `alternating_dirty_branch_update_cost`, 32 branches
of 48 solid leaves on a 640×640 logical surface. Each update changes one leaf's
opacity, cycling through the 32 branches. Across three alternating runs with
three samples each, after 32 warm-up frames, 64 retained updates went from
3,200 rebuilt segments to 192. Wall time was 88.282–177.058 ms before and
82.081–96.081 ms after (medians 95.587 and 85.513 ms).
All 436 active release tests, 443 combined-feature debug tests and the three
GPU workload gates passed.

## 2026-12-03 — Draw oversize shadows and rounded gradients inside the paint clip

The software painter previously allocated a full RGBA image for a large
shadow or rounded gradient, then rejected the image from its 32 MiB cache.
The next repaint repeated the allocation and raster. Effects now check their
byte cost before creating a surface. Oversize shadows use Skia's clipped mask
blur and oversize gradients draw their shader through an antialiased rounded
clip. Cacheable software effects retain their complete coverage raster.

Release Ryzen 7 7840HS, `oversized_effect_repaint_cost`, 4096×2160 pane with
24px corners and a 32×32 damage clip in a 160×120 buffer. Three alternating
old/new processes, three warmed samples of five draws each. The 8px blurred
shadow took 183.802–321.566 ms before and 10.686–28.496 µs after. The
translucent linear gradient took 540.056–554.237 ms before and
67.677–83.112 µs after. The original standalone surfaces occupied 34.9 MiB
and 33.75 MiB respectively.

Partial clips matched full replay byte for byte for shadows, linear gradients
and positioned-stop gradients on CPU, RTX 4060 Laptop and Radeon 780M.
The oversize shadow and horizontal gradient corners stayed within two channel
levels of their cacheable software equivalents. All 441 active release tests,
448 combined-feature debug tests and the three GPU workload gates passed.

## 2026-12-03 — Skip the bezel when glass damage lies in its flat interior

When the visible clip fits inside the proven flat rectangle, the lens draws
its interior shader directly and the rim can draw only its grain tile.
The software reference and both hardware adapters replayed the same
translucent 21×12 region byte for byte with full and partial damage, both
with and without grain.

Release Ryzen 7 7840HS, `glass_interior_damage_cost`, 500 warm draws with a
fixed 8×8 or 32×32 interior clip in a 500×310 pane. Source-backed lenses used
a 20px depth, 10px edge, 4px dispersion and a fractional wallpaper origin.
Nine samples from three alternating old/new processes, milliseconds per batch.

| Clip and effect | Previous | Direct interior |
| --- | ---: | ---: |
| 8×8 lens | 1.121–1.354 | 0.553–0.701 |
| 8×8 lens, 18% grain | 2.265–2.417 | 1.757–2.550 |
| 32×32 lens | 4.895–5.666 | 4.246–8.044 |
| 32×32 lens, 18% grain | 16.448–20.576 | 13.708–18.186 |
| 8×8 rim, 18% grain | 0.621–0.696 | 0.483–0.888 |
| 32×32 rim, 18% grain | 4.727–6.766 | 3.765–5.424 |

The grain-free software rim already skipped the interior and stayed below
0.14 ms per batch in both versions. All 443 active release tests, 450
combined-feature debug tests and the three GPU workload gates passed.

## 2026-12-03 — Compact clip masks for oversized rounded and scooped panes

An oversized picture shader exceeded the clip cache's estimated 32 MiB
admission budget and regenerated the whole shape on a subsequent sparse
paint. The renderer now rasterizes the curved boundaries at device density
into an immutable A8 image. A SkSL mask collapses straight interior spans in
8px blocks. A 4096×2160 pane with four 40px radii uses an 88×88 alpha tile
at 1× (7,744 bytes). Linear sampling preserves subpixel coverage when a pane
moves. The cache key includes the raster dimensions, and prepared scenes
retain the backing image.

Release on Ryzen 7 7840HS, `oversized_clip_mask_repaint_cost`. Each sample
paints a warm 32×32 corner clip ten times on a 128×96 raster target. Nine
samples per shape, alternating old and new binaries across three runs.

| 4096×2160 pane | Previous (ms) | Compact (ms) |
| --- | ---: | ---: |
| Rounded | 6.655–18.332 | 0.278–0.321 |
| Scooped | 7.024–16.006 | 0.281–0.537 |

A compact picture-shader prototype still let Ganesh choose different
multisample coverage on mixed arcs. Nearest sampling also shifted an edge by
a pixel at a fractional translation. The retained A8 result matched an
independent full alpha-mask raster within two channel levels on CPU, RTX
4060 Laptop and Radeon 780M at 1×, 1.25×, 1.5× and 2×, for asymmetric round
and mixed corners in all four orientations. Sparse pixels matched full paint
exactly. Combined-feature debug passed 458 active tests, release passed 451,
and all three release GPU workload gates passed.

## 2026-12-03 — Incremental immutable glyph and asset atlas snapshots

A growing page publishes the changed rectangle, including its one-pixel
gutter. It merges preceding batches in the same or smaller glyph-count size
class to bound texture identities. Unmerged cells retain their previous
image and coordinates. Overlapping snapshot bounds share the page's area
budget. Text, icons and image assets resolve source rectangles against the
matching immutable snapshot. Previously submitted pictures retain their
images across a merge or page reset.

Release, Ryzen 7 7840HS, 512 consecutive 16×24 glyph additions with a
refresh after each. Nine CPU samples per format, alternating binaries.
The alpha path published 1,637,774 bytes instead of 62,668,800 and took
0.677–1.387 ms instead of 1.484–3.535 ms. RGBA published 6,551,096 bytes
instead of 250,675,200 and took 1.108–2.128 ms instead of 6.276–7.202 ms
(`glyph_atlas_growth_profile`).

`glyph_atlas_upload_gate` drew each new glyph, flushed per publication and
waited for GPU completion after the sequence. Three runs per device. The
GLES probe counted the same 512 transfers, carrying 1,637,774 texels instead
of 62,668,800. Both versions produced the same target pixels.

| 512 draws and uploads | Whole-page (ms) | Incremental (ms) |
| --- | ---: | ---: |
| RTX 4060 Laptop, A8 | 27.666–34.626 | 9.241–9.715 |
| RTX 4060 Laptop, RGBA | 50.435–80.199 | 10.172–12.486 |
| Radeon 780M, A8 | 42.455–51.282 | 10.978–16.981 |
| Radeon 780M, RGBA | 45.199–60.527 | 12.962–14.499 |

Warm `gpu_workload_frame_cost_gate`, 920×900 logical at 2×, three alternating
runs with three 20-frame samples each. The 40-line text scene remained at
0.595–0.677 to 0.589–0.678 ms/frame on RTX and 0.850–1.262 to 0.844–1.181 on
Radeon. The asset scene ranged from 0.567–0.680 to 0.577–0.764 on RTX and
1.288–1.583 to 1.133–1.689 on Radeon. All recorded zero warm GLES bitmap
transfers. The three release GPU workload gates and 452 active release
renderer tests passed.

## 2026-12-03 — Share pixel-aligned GPU rounded fills across box sizes

GPU scenes and direct targets draw pixel-aligned rounded fills from one A8
lattice with a fixed corner at each end and a stretchable middle. The mask
uses the software painter’s independently rasterized corner coverage. The
thread-local cache holds 512 entries within 4 MiB. Overlapping corners,
radii above 96 device pixels and fractional placement use the existing path.

Release `gpu_rounded_fill_cost`, 1280×720 offscreen, 20 synchronized frames
of 256 translucent 76×41 fills at radius 13, five alternating samples per
variant. RTX 4060 Laptop took 17.419–21.925 ms for 20 frames with the region
and atlas and 10.296–14.127 ms with the lattice. Radeon 780M took
26.475–30.121 ms and 14.885–23.651 ms respectively.

Release `gpu_workload_frame_cost_gate`, 920×900 logical at 2×, 60 cards,
three alternating runs with three 20-frame samples per workload. Full Settings
ranged from 2.402–2.722 to 2.158–2.494 ms/frame on RTX and 3.548–4.136 to
3.446–3.879 on Radeon. Frosted-panel repaint ranged from 1.594–1.783 to
1.374–1.619 on RTX and 1.970–2.637 to 1.855–2.381 on Radeon. Warm frames
made zero GLES bitmap transfers.

Native Ganesh draw_rrect was rejected. It passed the mixed-scene visual gate
but changed opaque radius-13 edge coverage by up to 41/255 on both GPUs.
The lattice matched the software reference within two channel levels for
translucent uniform and asymmetric fills and matched full GPU paint exactly
inside the tested damage bands. The release suite passed 454 active tests.

## 2026-12-03 — Bound sparse painting of oversized rounded corners

Separated corners could allocate a symmetric raster twice the corner’s width
and height, even for one damaged pixel. The packed atlas could also exceed
its budget when wide and tall quadrants belonged to different corners.
Phasing an i32::MAX-wide box overflowed before paint. Coverage now checks
the scratch and packed extents before allocation. Large fills and rings
integrate horizontal spans over sixteen subpixel rows. Software shares each
span calculation across a tile row up to 128 pixels wide. GPU recording uses a
SkSL coverage mask. Wide straight border bands use one interior rectangle and
at most two fractional edges.

Release Ryzen 7 7840HS, `oversized_corner_repaint_cost`, 64×64 target,
4096×4096 box with a 1536px top-left arc, five 32×32 repaints per sample.
Three alternating runs, five samples each. A constant radius took
0.285–0.799 ms before and 0.096–0.246 ms after. Changing it by 0.125px each
paint took 134.228–271.648 ms before and 0.087–0.139 ms after. A GPU-style
tangent mask on software was rejected: the same constant-radius workload
took 1.177–2.049 ms and changing radii took 1.206–2.042 ms.

The opaque fill and translucent 7.5px border matched an independent 32×32
subpixel circle reference within four alpha levels on CPU, RTX 4060 Laptop
and Radeon 780M. Partial paint reproduced full paint exactly in the tested
region. The signed-width regression, 466 active combined debug tests, 459
active release tests and the three release GPU workload gates passed.

## 2026-12-03 — Record only named material inputs sampled by a repaint

Release Ryzen 7 7840HS, software Skia, `sparse_material_input_cost`.
A 256×24 surface contains two named 40×24 producers, each with 256 solid
children, and disjoint sampling materials. Each sample paints the same 8×8
region 50 times. Across three alternating runs with three samples each, an
unrelated region took 6.964–8.455 ms before and 0.032–0.042 ms after.
Repainting one consumer took 9.761–11.277 ms before and 6.176–7.586 ms
after. Unused inputs still participate in ambiguity and resource admission.

Stable painted producer commands and bindings now preserve unrelated damage.
A separate regression moved a producer child by 8 px. The sparse frame plan
kept sampling its former location until it published the updated source
stream alongside the new display commands. Retained color, movement, and
unrelated damage now reproduce a fresh render. The runtime fixtures for
same-component sources and imported offscreen sources both passed.

## 2026-12-03 — Skip the lens for GPU repaints wholly inside flat glass

Release `gpu_glass_interior_damage_cost`, 512×320 GPU target, one translucent
500×310 rounded pane with a 10px bezel, 20px depth and dispersion 4. Each
sample repainted an 8×8 interior 500 times with one flush per frame and a
final finish. Five alternating samples after warm-up, full lens vs flat sample:

| Adapter | Transform | Full lens | Flat sample |
| --- | --- | ---: | ---: |
| RTX 4060 Laptop | Identity | 5.691–6.623 ms | 4.015–4.554 ms |
| RTX 4060 Laptop | 11° rotation | 6.047–6.668 ms | 4.008–4.626 ms |
| Radeon 780M | Identity | 6.185–9.351 ms | 4.882–6.622 ms |
| Radeon 780M | 11° rotation | 6.647–9.214 ms | 4.120–5.601 ms |

The full and sparse test regions matched exactly with dispersion and with
grain on both GPUs. Applying the same shortcut to rotated software paints
shifted one channel by one level, so software and backend-independent
recordings retain the full lens for transformed draws. The 461 active release
renderer tests and three hardware workload gates passed.

## 2026-12-03 — Refract live pixels within the same surface

The client can now bend its own earlier content before drawing a pane. Empty
backdrops skip the pass. Compositor blur and wallpaper projection keep their
own source routing. Native Skia filters apply a bounded displacement field to
the blurred input. Red and blue sample separate offsets while green and alpha
use the central ray. The native map represents a neutral channel as 127/254
after unpremultiplication: 128/255 moved single-pixel stripes at depth 128.
The new map preserved center stripes through depth 512 on CPU and both GPUs.

The software root fast path copies the region Skia requests, blurs once and
samples all three channels from that immutable source. It paints the flat
interior directly. Nested, transformed and large inputs can use the native
filter graph. A cache entry includes the optical parameters and the exact
input pixels. Dispersion is proportional to the scaled ray, keeping the
channel spread consistent across output scales.

Release Ryzen 7 7840HS, `live_glass_frame_cost`, twelve 360×240 paints,
12px corner radius and bezel, 24px depth, 4px blur. Three alternating
runs, three warm samples each. Changing the source every frame took
182.484–233.620 ms without dispersion or 286.336–315.141 ms with dispersion
4 in the first working CPU prototype. The final path took 54.268–55.831 ms
and 50.227–51.263 ms respectively. Twelve static paints took 0.265–0.299 ms
and 0.278–0.304 ms. An intermediate cached native displacement field still
took 166.358–167.459 ms with dispersion on changing input (one run, three
warm samples) and was dropped.

Twelve changing GPU frames with a flush each and a final finish took
1.634–2.377 ms without dispersion and 3.120–5.008 ms with it on RTX 4060
Laptop. Radeon 780M measured 2.966–3.618 ms and 8.450–11.421 ms respectively
(one run, three warm samples). These are offscreen render times.

Tests exercise sparse replay after changing the content beneath a scooped
lens on CPU and both GPUs at 1×, 1.5× and 2×, premultiplied opacity-group
interpolation and a native-filter reference for the root software sampler.
465 release renderer tests, all three GPU workload gates and 361 element
tests passed.

## 2026-12-03 — Skip local glass sampling over a solid backdrop

Release `uniform_glass_repaint_cost`, Ryzen 7 7840HS, CPU raster at 1×.
A 640×360 solid surface holds a 280×112 pane with 4px blur, depth 24px,
edge 12px and dispersion 4. Each batch repaints a retained 8×8 interior
rectangle 100 times, including damage expansion, clear, selection and paint.
Across three alternating old/new process pairs and five batches per process,
the previous kernel repaint took 10.072–13.544ms. The solid-input path took
0.336–0.526ms. Local read regions went from one to zero.

Only ordinary solid paints covering the complete read rectangle, strictly
inside the backdrop root, qualify. Partial covers, corners, border bands,
shadow, content, scroll and compositing scopes can still require sampling.
A preceding procedural material can paint even a transparent box. Its layer
clip now participates in local backdrop detection. A translucent solid fixture
retains its rim, flat center, compositor region and one-pixel damage. An
entering source edge re-enables sampling and a departing edge disables it.
A red/blue material edge blurs at 1×, 1.5× and 2× on CPU, RTX 4060 Laptop
and Radeon 780M. All 474 active combined debug and 467 active release GPU
renderer tests passed. Both GPUs passed all three workload gates.

## 2026-12-03 — Compare native rounded overflow clips and share raster coverage

Release `gpu_rounded_clip_comparison`, 1280×720 offscreen, 20 synchronized
frames of 256 rounded 76×41 clips at radius 13, each enclosing two translucent
rectangle draws. In three alternating process pairs, five samples per variant,
the picture-mask baseline took 23.097–38.642ms on RTX 4060 Laptop (median
23.861), and 34.090–63.564ms on Radeon 780M (median 51.271). Shared raster A8
masks took 23.492–24.618ms (median 24.114) and 43.472–70.930ms (median
49.475). Ordinary axis-aligned clips now reuse software coverage on the GPU
with comparable warm frame cost. A 2560×1600 logical clip at 1.5× and radius
40 uses a 132×132 mask, including its straight interior spans.

Native GPU clipping took 13.419–27.260ms and 18.957–47.855ms in the baseline
runs. We rejected it on coverage. For an asymmetric 76×48 clip filled with
opaque white, at scales 1, 1.25 and 1.5, native coverage differed from raster
by up to 77/255 and changed by up to 75/255 under sparse damage. Shared A8
coverage differed by at most 1/255 and reproduced each sparse pixel exactly
on both GPUs. Applying the uncompressed texture directly was also rejected:
a one-pixel image repaint differed from a full software paint, and its GPU
timing showed no consistent gain. Baking ordinary rotated clips blurred
their silhouette in the rotated-rim fixture, so they keep their vector mask.
Both GPUs passed the three rendering workload gates.

## 2026-12-03 — Reuse released GPU popup targets and compositor imports

Release `scene_worker_popup_allocation_cost`, Radeon 780M via Mesa EGL.
Each batch creates and removes 24 separate 360×240 scene canvases, renders
one complete frame each, reads it back, acknowledges it and returns its
compositor lease. Size classes allocate 384×256 buffers. Across three
alternating process pairs of five batches, the old worker exported 24
different textures per batch and took 13.223–52.334ms (median 19.049).
The pool used one texture and took 7.810–45.926ms (median 12.174).
Excluding each process’s first batch, the ranges were 13.223–27.660ms and
7.810–13.567ms. These timings include worker synchronization and readback.

Only released exports enter the four-size, 32 MiB worker pool. Allocation
pressure can reclaim it. On reassignment the complete retained texture
and export padding are cleared. A two-slot test kept one compositor lease
outstanding, reused the other texture for a smaller new surface, and checked
transparent pixels both inside its viewport and outside it in the export.
A retired lease stays retired after a late duplicate release.

`reopened_scene_reuses_the_wayland_import_for_its_texture` made three
independent scenes and observed the same exported target and protocol buffer
object after three live compositor round trips. The live scene presentation
test also rendered and committed six frames. All 121 active GPU presentation
library tests, all 472 release renderer tests, and both GPUs’ three workload
gates passed.

## 2026-12-03 — Apply opacity directly to image-only leaves

A background image over a transparent leaf can take opacity in its image draw.
The renderer keeps group compositing when another paint overlaps the image.
The retained-list regression switches between an image and a solid fill behind
the same image. Direct and grouped pixels across five opacity values at 1×,
1.5× and 2× differed by at most two channel levels on CPU, RTX and Radeon.

Release `leaf_image_opacity_cost` and `gpu_image_leaf_opacity_cost`: 256
30×30 tiles on a 512×512 surface, each sampling a translucent 48×48 PNG at
opacity 0.625. Each sample paints 30 complete frames. CPU results cover nine
samples in three alternating process pairs. Each GPU ran three trials in
alternating order with a finish after every frame. The GPU reference adds an
empty child to retain group compositing. Times are milliseconds per 30 frames.

| Target | Corner radius | With groups | Direct |
| --- | ---: | ---: | ---: |
| CPU Ryzen 7 7840HS | 0 | 213.900–398.122 | 201.050–203.180 |
| CPU Ryzen 7 7840HS | 7 | 289.037–298.321 | 249.493–267.654 |
| RTX 4060 Laptop | 0 | 149.539–192.794 | 25.815–26.669 |
| RTX 4060 Laptop | 7 | 159.193–166.279 | 50.359–50.708 |
| Radeon 780M | 0 | 206.733–238.930 | 62.292–81.982 |
| Radeon 780M | 7 | 219.386–258.644 | 97.488–158.958 |

The optimized list emits zero offscreen opacity groups for these tiles, down from 256.

## 2026-12-04 — Service field index and Settings audio labels

Removed the node-to-field map whose only reader was a unit test. The field-to-node index still drives targeted invalidation. In a standalone Rust release benchmark (opt-level 3, thin LTO, one codegen unit, release workspace dependencies), each flat tree had one root with no reads and N−1 leaves with 0, 1 or 8 distinct fields of the same service. Timings cover index construction, one checked reverse lookup and destruction. Tree allocation was outside the measured interval. Five alternating before/after runs, mean microseconds per iteration per run. Each run used 1000000/N iterations for empty reads and 20000/N otherwise. No gate was defined.

| Nodes | Reads per leaf | Before (µs) | After (µs) |
| ---: | ---: | ---: | ---: |
| 100 | 0 | 0.23–0.28 | 0.24–0.27 |
| 100 | 1 | 25.22–28.05 | 9.72–11.49 |
| 100 | 8 | 173.56–179.93 | 79.34–88.91 |
| 1000 | 0 | 2.35–2.57 | 2.32–2.62 |
| 1000 | 1 | 271.95–374.24 | 107.51–117.13 |
| 1000 | 8 | 2064.32–2535.15 | 892.68–1052.14 |
| 10000 | 0 | 48.94–59.59 | 45.90–57.92 |
| 10000 | 1 | 5490.14–8365.82 | 2332.48–2594.88 |
| 10000 | 8 | 31201.44–34251.65 | 10881.74–11624.40 |

Removed two unused script globals from the Settings audio effect. In three runs of a Luau host harness (optimized Rust driver), 100 audio effect executions at volume levels 1–100 performed 200–200 mute/unmute translation calls before and 0–0 after, excluding initialization and template evaluation. The mounted release Settings fixture verified both visible button labels across English and Slovak locale changes and a mute state change. Reverse lookup, narrow invalidation and audio patch tests passed.

## 2026-12-09 — Raster lens tiles for wallpaper glass

`backdrop/lens_cache.rs`: a lensed wallpaper pane on a raster canvas renders its shader colours once per geometry into an f32 tile and then draws them through the same rounded-rect draw, so edge coverage is unchanged. Skipped on GPU, for transformed panes and with grain; tiles are made on the second paint of a geometry, capped at 16 MiB per thread and 6 MiB per tile. Gate/workload: release `cargo test -p mesh-core-render --features renderer-gpu --release --lib liquid_glass_material_cost -- --ignored` with Liquid tokens (circle bezel, dispersion 2.5, reflection 0.7, 2880x1800 output, forest.jpg and synthetic wallpapers), direct and cached alternated in one process, 6 invocations × 5 runs of 20 frames: dock shelf 860x90 17.3–31.9 → 0.57–1.08 ms/frame; dock hover (100x100 damage plus 64x64 lens) 3.3–9.3 → 0.12–0.37 ms; floating bar 2856x46 28.2–50.2 → 1.0–2.6 ms (high ends under load average 10–17 from concurrent builds). GPU 0.02–0.05 ms/pane, unchanged. Component `glass_dock_cpu_raster_timing_profile` (release, deferred, 3 runs, separate binaries under load): replay mean 21.3–24.1 → 4.1–5.9 ms, total mean 35.4–39.1 → 11.2–15.1 ms. Parity: `cached_lens_pane_matches_drawing_it_directly` is byte-identical across circle and squircle, scooped corners, fractional translations and clips. Without the cache, the Liquid features cost: per-sample tone 3.5–4 ms and dispersion about 3.5 ms of the dock's 17 ms; reflection and the circle profile almost nothing.

## 2026-12-09 — Change-proportional wallpaper eligibility scans

`wallpaper_beneath_origin` ran on every event-loop turn for each visible layer surface, scanning that surface's display list (`backdrop_read_extent`) and the wallpaper's (`backdrop_source_covers`). Each `SurfaceTarget` now keeps `BackdropScans`, keyed on display-list generation, a held first-node identity (which guards lists rebuilt at a seen generation) and the size or rect read. Workload: release `backdrop_eligibility_turn_cost`; 6 layer surfaces (wallpaper source, top bar, bottom dock, bottom-layer widgets, 2 hidden panels); 20,000 idle `components_have_ready_render_work` calls × 7 samples; baseline and candidate interleaved for 6 rounds on a loaded machine (medians of 7 samples). Bar with 121 commands: 6.0–8.9 → 3.6–6.5 µs/turn. Bar with 625 commands: 8.4–11.6 → 3.5–4.6 µs/turn; cost no longer scales with command count. Without wallpaper tracking the same check costs 0.16–0.49 µs/turn; the remaining ~3.3 µs is placement-identity and geometry lookups. Live idle the same day (quietest 60 s of the user's release shell, `/proc` sampling): 2.23 s CPU/min, 76 voluntary wakeups/s, main thread 18/s, driven by the 1 Hz glass-bar seconds clock and Hyprland window-title events.

## 2026-12-09 — Share the stored service snapshot with frontend delivery

`LatestServiceState` holds its snapshot in an `Arc`. Admitted updates, bound-state publishes and replays now give recipients that `Arc` through `SharedServicePayload::from_shared`; before, the shell made a second deep copy of each update for its recipients, and replay's clone of the state map is now shallow too. Release `shared_service_payload_construction_profile`, 2,000 constructions × 5 rounds: the 24,106-byte apps snapshot (160 installed entries) took 100.5–115.3 µs copying vs 31.1–35.3 µs sharing (both include the fingerprint); a 32-bar visualizer snapshot 0.61–0.92 vs 0.42–0.64 µs. End to end, release `glass_service_delivery_profile` (shipped Glass profile, 13 components, 8 hidden and prewarmed, shell-thread CPU time, three interleaved pairs) cannot resolve it: apps 2.03–3.94 ms/update and visualizer 2.37–3.74 ms/update in both builds.

The same profile shows where delivery time goes: Luau effects run inside `handle_shared_service_update` when no template reads the changed fields. Hidden `glass-dashboard` spends 1.51–2.20 ms per visualizer update, hidden `radial-launcher` 1.59–2.54 ms per apps update, visible `glass-widgets` 0.86–1.30 ms per visualizer update. Settling all hidden components afterwards costs 12.4–24.9 µs per update (about 1.7 µs each). The 2026-11-26 popup-input change was re-measured: `popup_input_preparation_profile`, 18 samples of 500 pointer preparations on a 2,113-node popup, 81.9–193.5 µs for the shipped path vs 1.90–3.65 s with subtree copying; no cache needed.

## 2026-12-10 — Exec without per-call threads; pooled host I/O threads

`mesh.exec` ran each command on a new worker thread with two new pipe-reader threads. A suspended call (in a coroutine) first started a `TaskIo` thread, so it started four threads per call. Now a synchronous call starts none (the command polls its pipes and pidfd on the caller's thread). A suspended call reuses a pooled host I/O thread and starts one only when none is idle. These thread counts follow from the code; they were not measured. Wall time, release, `cargo test -p mesh-core-scripting --release --lib -- --ignored --nocapture --test-threads=1 short_exec_latency_profile task_exec_latency_profile`, 200 `true` runs per sample, 3 samples per invocation, load average about 13 from concurrent builds:

- `short_exec_latency_profile` (synchronous `ExecService::run`): before 406.6–424.7 ms (one invocation); after 356.3–425.2 ms and 363.9–389.1 ms (two invocations).
- `task_exec_latency_profile` (new; `mesh.exec` awaited 200 times inside `start`): before 440.5–443.8 ms; after 558–651 ms in the first invocation and 423.0–439.4 ms in the second.

Fork/exec dominates and machine load swamps the difference, so this claims no latency change. What changed is the thread count, and that exec capture and shutdown are now bounded (see the December log).

## 2026-12-10 — Live scroll and resize load: pixel-snapped scrolling, layout-only resizes, in-place child props

New ignored live gate `live_scroll_resize_load` (`crates/core/shell/src/shell/component_integration/live_replay/load.rs`): the real `Shell` under the Glass profile on Hyprland 0.56 (eDP-1 2880×1800 at 1×, 120 Hz), GPU scene path (Radeon 780M), release build, run inside `nix develop` (outside it libEGL is missing and the shell silently takes CPU/SHM). Settings opens on Appearance and is scrolled with 120 touchpad events (6 px, 8 ms apart) down and up, then 14 wheel notches (dy 15, 45 ms apart) down and up, each window followed by a 900 ms tail; then Settings is promoted to a window, floated, and resized by Hyprland IPC 150 times 8 ms apart (width 840–1360, height 720–900). Per window it reports main-thread `total_surface_render`, GPU completions actually presented, present intervals and `display_latency`. `nix develop -c target/release/deps/mesh_core_shell-* shell::component_integration::live_replay::load::live_scroll_resize_load --exact --ignored --nocapture --test-threads=1`; `MESH_LOAD_TRIGGERS=1` prints stage records per trigger.

Before, three runs: touchpad 1.8–3.1 ms/frame, present interval p50 8.4–24.5 ms; wheel 5.6–6.7 ms/frame (paint traversal 4.1–5.1 ms), present interval p50 12.8–15.5 ms, i.e. 65–78 fps on a 120 Hz panel. Window resize (then still tiled; the float dispatch used an action Hyprland ignores) rendered 23 frames at 54–70 ms (restyle 20–26 ms) and presented 1 of them in 2.1 s. After, three runs: touchpad 2.0–2.4 ms, p50 8.3–8.4 ms; wheel 2.0–3.0 ms, p50 8.3–8.7 ms; floating window resize 17.0–18.0 ms/frame with restyle 0.00 ms, all 45 rendered frames presented, interval p50 25.9 ms.

`live_desktop_widget_resize` (glass widgets media card dragged 100 px over 100 moves 16 ms apart): 16.2 ms/frame (p90 20.7) before, 6.6–6.7 ms (p90 7.7–8.0) after in two runs; GPU commits 98 → 115–116.

Causes and fixes:

- Smooth wheel scrolling published eased fractional offsets. Rounded-shape coverage is cached per device phase (`painter/rounded.rs`), so every frame re-rasterized every visible corner on the CPU inside scene recording, and the retained-pixel scroll shift needs whole-pixel deltas. Wheel animation and direct touchpad offsets now publish device-pixel offsets, as momentum already did; touchpad keeps the unrounded position in the gesture's inertia record so sub-pixel deltas accumulate, and the final wheel frame lands on its exact target. Reduced motion keeps unrounded touchpad offsets.
- A surface resize invalidated STYLE and took the full-restyle branch, which resolves every node without the finalized-style cache; the finalized-style cache itself keyed on the raw container size. Resizes now raise CONTAINER, and the paint resolves it against the rule index's container-query outcome (`ContainerKey`, a bitmask of the distinct `@container` queries that match): only a flip restyles, otherwise the frame is layout-only. SURFACE_CONFIG frames (a surface re-reporting its measured size after every resize) also reuse retained styles instead of restyling fully.
- For a toplevel the root's own size changes while the layout engine's available size does not, so each resize started a 250 ms layout animation and a run of animation frames. Resized surfaces now snap their layout changes.
- The GPU path dropped any completed scene whose surface extent changed before import. Under continuous resizing every frame was stale on completion. Windows now commit the frame at the size it was laid out for, declaring that size as window geometry and input region; layer surfaces and popups keep the strict check.
- A child's changed props queued a full child-subtree rebuild at paint (`render_import`: template evaluation and style resolution for the whole card) and the replaced subtree forced a full-tree restyle. Child prop changes now write the new props into the live child runtime and patch the child bindings that read them in place, through the same per-node patch as parent bindings. A prop read by structure (`{#if}`, a loop, a nested component's props), a changed prop-bound handler call, or a child without a live local runtime keeps the subtree refresh. Pointer drags whose `pointermove` handler runs now count as direct manipulation, so geometry they drive follows the pointer instead of animating.

Profiles behind these (perf, DWARF, `-k CLOCK_MONOTONIC`, sliced to the workload windows printed by the gate): wheel frames spent 26% of main-thread time in `rounded::draw` → `rasterize_corner` → Skia `AAAFillPath`; resize frames 36% in `restyle_subtree_with_index` and 14% in accessibility normalization; widget drags 20% in `render_import`. Remaining resize cost is spread over full-tree passes (layout 12%, frame snapshot capture 11%, retained fingerprints 10%, display list 9%, paint 10%, annotation 8%); remaining scroll presents are bounded by GPU raster of the glass Settings surface (display latency p50 11–14 ms).

Tests: `resize_restyles_only_when_a_container_query_flips`, `finger_and_wheel_scroll_offsets_land_on_device_pixels` (1.5× scale), updated `computed_component_props_refresh_child_without_rebuilding_parent` (child text patches at write time, nothing queued) and `smooth_scroll_ticks_are_paint_only_and_do_not_request_a_second_pass` (a 60 s animation's first tick no longer moves a whole pixel; 1 s now). Runtime lib (release): 806 passed, 3 failed, all present with every change here disabled or caused by other lanes' uncommitted module edits (`animated_ancestor_scoped_update_leaves_nothing_for_a_full_update`, `toasts_drop_from_the_top_and_stack_newest_first`, `app_wedges_highlight_under_the_pointer`). `mesh-core-elements` 363/363 and `mesh-core-presentation` (gpu) 121/121 passed.

## 2026-12-10 — Live Glass replay: dock hover rebuilds and per-frame animation diagnostics

`live_glass_replay` had stopped at Settings (its nav lookup took the fourth `settings-nav-item`, which is now Display); it now finds Appearance by label. `MESH_REPLAY_FRAMES=1` prints each workload's window and per-frame `total_surface_render` times. Same machine and build as the entry above, GPU path, release, inside `nix develop`.

- Dock hover sweep (20 tiles, 6 moves each 16 ms apart): every first frame on a new tile cost 5.5–8.4 ms against 1.0–2.0 ms for the rest, because it rebuilt the dock tree (annotation 374, layout construction 187, validation 374 visits). Effect writes are patched only when every changed member's readers are indexed; `props` was reported changed on every sync, and the embedded `@mesh/app-launcher` import's `side={props.desktop_layout …}` binding is not in the binding index, so the patch declined. `props` "changed" because state compared JSON exactly: the host published `64`, Luau arithmetic stored `64.0`, and the two alternated forever (179 `64`↔`64.0` flips in one run, with smaller `60` and `15` flips). Reactive state, `set_member_states` and per-item list deltas now compare numbers by value. Tile-change frames are 2.0–3.1 ms; reverting only this comparison brought back 20 full frames at 7.1–8.4 ms in the same run. Mean dock frame 1.98 → 1.64–1.72 ms.
- Spectrum (120 `mesh.visualizer` updates 33 ms apart, dashboard and widgets visible): every patched node was re-resolved a second time with diagnostics, only to report animation-token diagnostics, 11% of the shell thread in the workload window. The diagnostics are now memoized per node on what can change them under fixed rules, props and container (tag, module, state, promotion, class, id, part, hidden, and inline declarations that are animation or transition properties, custom properties, or contain `var(`/`prop(`/`animation`); a bar's literal `transform: scaleY(…)` cannot. Their share fell to 0.35%; `total_surface_render` per update 2.68–2.79 → 2.35 ms (dashboard) and 2.29–2.36 → 1.93 ms (widgets); shell-thread samples in the window 2149 → 1942. The same error is no longer re-reported every frame. Remaining: Luau effects and their state sync are 24% of the window.

Unchanged in this replay: Settings scroll 0.88–0.93 ms/frame, idle bar clock 2.1–2.9 ms per second tick. The replay's dock visit-envelope assertion still fails: the live dock tree has 187 nodes (it embeds the launcher), the CPU fixture's 64, so live disclosure refresh (187 vs 64) and child-surface request visits (170 vs 60) exceed the fixture's envelope.

Tests: `integer_and_double_forms_of_a_number_are_not_a_mutation` (fails with exact JSON equality). Runtime lib 806 passed with the same 3 pre-existing failures; scripting 448 passed.

## 2026-12-10 — Idle cost of a long-running session: audio backend polling cascade, page-scoped Settings subscriptions, focused-input lookup

The user's running shell (release build of 2026-12-09, up 9 h 51 min) used 10.06 s CPU per 30 s idle (`/proc` utime+stime, 100 Hz ticks), 237 voluntary wakeups/s across threads, and 1.29 GiB RSS (1.04 GiB anonymous). A 10 s `perf record -p` (499 Hz, 2894 samples) put 23.6% of samples in short-lived `wpctl` processes: 28 of them in 10 s, in bursts of about eight every 3 s, about 50 ms CPU each. `pw-mon` reported no Node or Metadata change in 8 s, only 21 PipeWire client connect/disconnect pairs, every one a `wpctl` run. Both audio backends had lost their native `pipewire.observe` subscriptions during the session: `@mesh/wpctl-audio-devices` fell back to polling every 3 s and never subscribed again, and each poll ran `wpctl status` plus one `wpctl get-volume` per stream, counting cava's capture ports (`monitor_FL`, `input_FL`, …) as streams; `@mesh/pipewire-audio` fell back to `pw-mon` for good, which reports every one of those `wpctl` runs as an external client and refreshes on it. Fixes: `wpctl-audio-devices` re-subscribes on its next poll while the native monitor is down, and reads only top-level stream entries; `pipewire-audio` retries the native monitor when it closes after running at least 5 s, and its 30 s safety poll leaves `pw-mon` for the native monitor once that works (`mesh.close_stream`). Tests: `bundled_wpctl_audio_devices_reads_streams_without_their_ports`, `bundled_wpctl_audio_devices_resubscribes_after_its_monitor_closes`, `bundled_pipewire_backend_returns_from_pw_mon_to_the_native_monitor`.

The same session's log has 34 `@mesh/settings::PrefsPage` effect runs aborted by the 50 ms sandbox frame-time budget. That effect subscribed to every source any page reads, including `hw.memory_available_bytes` and `device.uptime_seconds`, which change every second, so the current page rebuilt every second even with Settings hidden. Wi-Fi, Bluetooth, Device and Audio sources are now read only by their own pages. Not measured; the fresh idle gate below starts Settings on a page that read none of them.

On every shell turn `text_input_state` resolved the keyboard-focused surface's focused key by walking the tree twice (`is_input_key`, then `find_node_by_key`): 17.3% of shell-thread samples in a 6 s `perf record -t` of the running session. The resolution is now cached per retained-tree generation and focused key. Not re-measured on the new build.

New ignored live gates in `live_replay/load.rs`, sandboxed config and private IPC socket, replay layer namespaces:

- `live_idle_load`: the Glass profile with its real backends, 8 s boot, then `MESH_IDLE_SECONDS` (20) measured. Shell thread 7–9 ms CPU/s, process 21–26 ms/s across four runs (10 ms tick resolution), only the bar's 1 Hz clock rendering (1.1 renders/s, 2.9 ms/s). RSS 551 MiB, 406 MiB anonymous, at 18 s.
- `live_memory_churn`: Settings, dashboard and radial launcher shown and hidden together 30 times (700 ms shown, 500 ms hidden). Anonymous memory 245.9 → 286.9 MiB over the first five cycles, then 286.9 → 288.0 MiB over the remaining 25: warm-up, no growth per cycle.
- `live_profile_switch_memory`: Glass ↔ `desk` switched 6 round trips, 4 s apart. Anonymous memory grew 13.6, 9.4, 20.3, 19.3, 21.0 and 20.5 MiB per round trip (247.3 → 351.4 MiB): profile switching leaks about 20 MiB per round trip.

## 2026-12-10 — Profile switches no longer grow resident memory: two malloc arenas

`live_profile_switch_memory` (entry above) grew anonymous memory 13–21 MiB per Glass ↔ `desk` round trip. Per-round-trip samples after two Luau full collections and glibc `mallinfo2()` (main arena) separated the causes on the CPU path (`MESH_RENDER_GPU=0`, 8 round trips): the shared Luau heap stayed at 4.9–5.2 MiB, live malloc allocations grew 128.7 → 135.2 MiB (about 1 MiB per round trip), and free memory held in the arena grew 229.6 → 395.6 MiB. `malloc_trim(0)` before each sample only made the growth noisy. Switch work runs on several threads (graph reads, candidate preparation, rasterization) and glibc gives threads their own arenas; memory freed into one arena does not serve allocations in another. `MALLOC_ARENA_MAX=2` bounded it (GPU path, 8 round trips): RSS alternated between 345 and 381 MiB with the two profiles; `=4` alternated between 217 and 268 MiB anonymous with no trend but wider swings. `mesh-shell` now calls `mallopt(M_ARENA_MAX, 2)` first in `main` (`limit_allocator_arenas`), and the gate applies it too (`MESH_SWITCH_ARENAS=default` measures glibc's default): anonymous memory 200.7 → 208.2 MiB over round trips 1–8, against 249.9 → 328.7 MiB over 6 before. The remaining ~1 MiB per round trip is live data and is not yet attributed.

Frame cost with two arenas, `live_scroll_resize_load`, three interleaved pairs on a loaded machine (load average 6–7 from unrelated Luau test runs and a Wine process), shell-thread ms per frame, default then two arenas: touchpad 2.15–3.17 vs 2.03–2.94, wheel 2.16–3.44 vs 2.06–3.41, window resize 17.5–20.5 vs 18.3–19.9 plus one 63.5 outlier in a run where the resize phase presented only 2 frames. No difference beyond the noise.

## 2026-12-10 — Relaid frames refresh retained geometry only

On a layout-only frame (a resize that flips no container query) the broad-restyle fallback handed the whole tree to `synchronize_changes` as one subtree, which re-snapshotted every node: `hash_style_fields` alone was 5.4–6.6% of shell-thread samples in the resize window (perf, DWARF). Such frames now record the nodes whose runtime annotation changed and synchronize with `synchronize_relaid_tree`: every other node keeps its style, attribute, state and child snapshots and refreshes only geometry; annotation-changed nodes and animation-sampled nodes take the full snapshot. A frame with patched bindings, entering or closing children, or an animation-only frame is not relaid.

Writing this exposed a bug in the layout-only restyle branch added earlier today: a binding-patch frame whose dirty set was `LAYOUT|PAINT|METRICS` took it ahead of the targeted restyle and left the patched nodes unrestyled. `patched_frame_layout_visits_scale_with_the_patch` caught it once the geometry-only sync also kept the stale attributes (scoped and full pixels diverged on turn 3). The layout-only branch now applies only when no targeted restyle is pending.

`live_scroll_resize_load` window resize, `render_object_sync` stage per frame, at load average 13.8–14.7 from unrelated processes: 2.68–2.73 ms before (three runs), 0.79–0.96 ms after (three runs); `total_surface_render` 19.2–19.6 → 15.7–18.6 ms. Runtime lib with `MESH_VERIFY_RETAINED=1` (asserts every retained record after every frame): 806 passed, the same 3 pre-existing failures; `resize_restyles_only_when_a_container_query_flips` now also asserts retained completeness. `liquid_glass_launcher_keeps_results_viewport_with_many_apps` failed once in a parallel run and passed 3 of 3 alone; it is on the layout-animation lane's recorded baseline.

## 2026-12-10 — Frame snapshots refresh only the geometry of nodes that only moved

`FrameSnapshot::capture_dirty` cloned each dirty node's attribute map and computed style, recomputed its accessibility info and its ancestors' semantic text, and the previous snapshot's nodes were then dropped: 9.4% plus 3.4% of shell-thread samples in the resize window. `capture_dirty_split` takes the dirty nodes whose retained flags are exactly `LAYOUT` and whose eligibility policy is unchanged, and refreshes only their layout and semantic bounds; others take the existing path. Shell-thread sample shares in the `live_scroll_resize_load` resize window (perf, DWARF, 1999 Hz), before this entry and the previous one → after both: snapshot capture 9.4% → 5.6%, snapshot teardown 3.4% → below 0.1%, `update_retained_node` 11.5% → 4.0%, `hash_style_fields` 6.6% → 1.3%, `publish_frontend_frame` 3.8% → 2.0%. Absolute times in that run are not comparable (recording overhead at load average 13–14). Remaining resize work: Taffy layout 14.8%, retained display list 11.0%, full annotation 8.3%. Elements lib 363/363; runtime lib with `MESH_VERIFY_RETAINED=1` 805 passed, the 3 pre-existing failures plus `launcher_layout_switch_animates_the_panel_inside_one_popup_envelope`, a wall-clock animation test that passed 3 of 3 alone and in two parallel runs of the Glass group.

## 2026-12-10 — Raster cache sized for the wallpaper picker

New ignored live gate `live_parallax_scroll_load`: the parallax picker with 16 cached 1600×900 panoramas (`~/.cache/mesh/wallpaper-panoramas`), three bursts of eight wheel notches 48 ms apart. Image raster worker time per frame was 1.82 ms at the 16 MiB raster cache: the picker's pictures at two scales did not fit and were resampled again while scrolling. 64 MiB: 0.37–0.56 ms; 48 MiB (now the budget): 0.61–0.78 ms, two runs each at load average 12–15. Shell-thread frame cost 3.6–3.9 ms throughout. Present intervals over 12.5 ms stayed at 58–83 of about 300 at every budget: the picker's cadence is limited on the GPU/compositor side (display latency about 11 ms), not by these rasters. `mesh-core-render` tests were not run: its lib test target does not compile (`painter/tests/skia/rounded_damage.rs:605`, another lane's uncommitted edit).

## 2026-12-10 — Spectrum bars as one native shape; Rust-evaluated style directives over loop locals

Each 30 Hz `mesh.visualizer` update ran a Luau effect per spectrum that rebuilt a 24-item list of `scaleY(...)` strings, synchronized it back to JSON, patched 24 keyed nodes (one Luau binding evaluation each), restyled them and repainted them, on both the dashboard player and the desktop widget. `shape type="bars"` draws all bars as one filled node from a `values` attribute (fractions, or a JSON array bound straight from a service field), with `gap`, `border-radius` and a `min` floor; both spectrums now bind `values={visualizer.active == true and visualizer.bars or nil}` with no effect. The gradient now spans the strip rather than each bar.

`live_glass_replay` spectrum window (120 updates 33 ms apart, dashboard and widgets visible), shell-thread perf samples at 1999 Hz: 2295 (29% of a core) on the build before this entry, 782 (10%) after, at load average 16 from unrelated processes. `total_surface_render` per update: dashboard 2.82 → 1.16 ms, widgets 2.40 → 0.97 ms.

Separately, a style binding made only of literals and `style:prop={item.field}` directives whose paths start at template locals is now evaluated in Rust (`CompiledExpression::style_parts`, `local_style_binding`): string and nil/false values append as the Luau helper would; numbers, tables and errors still go to Luau. `patch_template_bindings` fell from 5.5% to 3.8% of shell-thread samples in the same window on the build before the shape change.

Tests: `bars_rise_from_the_bottom_with_gaps_and_a_floor`, `style_directives_over_reference_paths_expose_their_parts`; the two Glass spectrum tests now assert the bars' values. Runtime lib 806 passed with the 3 pre-existing failures. `observatory_renders_live_readings_and_localized_instrument_labels` failed deterministically at 09:40 with every change of this entry disabled and passed again at 10:05; it depends on the time of day (untracked module of another lane).

## 2026-12-10 — Relaid frames annotate scoped

A relaid frame (layout-only, see the relaid entry above) changes no annotation input, yet it projected every node's runtime annotation before layout: `annotate_runtime_tree_inner` was 8.3% of shell-thread samples in the `live_scroll_resize_load` resize window. Such frames now take the scoped annotation path (nodes whose inputs changed, plus scroll containers); overflow is refreshed after layout from the layout's changed set as on other scoped frames. In the same window `annotate_runtime_tree_inner` no longer appears and `finalize_tree` fell from 27.6% to 15.3% (perf, DWARF). Frame mean 16.5–16.8 ms at load average 11–12, within the previous runs' noise. Runtime lib with `MESH_VERIFY_RETAINED=1`: the pre-existing failures plus intermittent `patched_frame_layout_visits_scale_with_the_patch` / `keyed_list_item_patches_preserve_pixels_and_structural_fallbacks`; both pass alone, and the `invalidation::basic` group failed identically (only the pre-existing `animated_ancestor_scoped_update_leaves_nothing_for_a_full_update`) with this change disabled.

## 2026-12-10 — Correction: spectrum bars measured without repainting

The "Spectrum bars as one native shape" entry above overstates the win. The retained paint-input hash and display-list signature for `shape` did not include the new `values` and `min` attributes or the computed `gap`, so a new sample restyled the node but produced no damage and the bars never moved; that run measured frames that painted nothing. Both hashes now include them (`bar_values_and_gap_repaint_their_shape` fails without this).

Same-load A/B of `live_glass_replay`'s spectrum window, swapping only the two module sources, load average 6.7–8.6: per-bar list `total_surface_render` dashboard 4.54–6.23 ms, widgets 4.13–5.85 ms; bars shape dashboard 3.18–3.84 ms, widgets 2.22–2.80 ms. Display latency is 28–36 ms either way.

`resolve_container_dirty` recomputed the container-query key (and deep-compared the rule list in `StyleRuleIndex::is_for`) on every paint; it now runs only when the surface size or UI scale changed. In the spectrum window `container_query_key` fell from 2.8% of shell-thread samples to absent and `is_for` from 3.3% to 2.0%.

## 2026-12-10 — Idle CPU and memory: backends without helper processes, layered loop locals

`live_idle_load` (Glass profile, real backends, release, `MESH_IDLE_PROFILE`, `MESH_IDLE_SECONDS`; it now also reports `heap_in_use_mib` and `heap_growth_kib_per_min`, and `MESH_IDLE_EXIT=1` ends the process at the window's end so heaptrack reports the idle heap as leaked).

- `power-profiles-daemon` ran `powerprofilesctl` (a Python script, ~0.23 s CPU per call) for every refresh, twice per refresh, including on bus signals. It now reads and sets `net.hadess.PowerProfiles` properties with `mesh.dbus_call`; no subprocess. `live_power_profiles_idle_on_daemon_signals` checks the profiles are read.
- `backlight-brightness` gated its attribute watch on `has_capability("fs.watch")`, which never matches the scoped `fs.watch:/sys/class/backlight/*/actual_brightness` grant, so it polled `brightnessctl` every 2 s forever. It now starts the watch and falls back when `watch_path` declines. `live_backlight_idles_on_its_attribute_watch`.
- `nmcli-network-details` re-read everything (five `nmcli` calls) on access-point strength noise; strength-only signals now re-read the scan list (one call). `network_details_rereads_only_the_scan_list_on_strength_changes`.
- `cava-visualizer` published every frame of near-silent noise (levels of a few thousandths), redrawing the desktop spectrum at 30 Hz for no visible change; levels are now hundredths and an equal frame is not republished.

Helper processes started in the idle window after boot: `brightnessctl` 5, `nmcli` 4, `playerctl` 1, `pgrep` 1 per ~9 s before; `nmcli` 4, `playerctl` 2, `pgrep` 2 per 20 s after. Shell-thread CPU 8.3–8.6 ms/s, process 26–29 ms/s with no audio playing (load average 9–15 from unrelated processes; the earlier 17 ms/s included the spectrum).

`{#for}` iterations deep-copied every enclosing loop's locals into their own map, which retained nodes keep, and every expression converted the whole map to a Lua table. `TemplateLocals` is now a chain of single bindings sharing the enclosing iteration's, and expressions receive only the locals they reference. heaptrack at the end of a 20 s idle window: 338 → 274 MiB still allocated, peak heap 399 → 343 MiB; the 59 MiB of `serde_json` clones under `template_locals` is gone. VmRSS 550–555 → 485–512 MiB, VmHWM 637 → 524–538 MiB.

## 2026-12-10 — Resize: re-wrap shaped text; per-turn deadline and output-size caches

Text layouts were cached by their wrapping width, so every width a window resize passed through re-shaped every wrapped label (`Shaping::Advanced`). A miss now looks up the last layout of the same text and style at another width (`shape_key`) and re-wraps it with `set_wrap`/`set_size`, which reuses cosmic-text's shaped lines. `a_new_wrapping_width_rewraps_shaped_text_with_fresh_results` checks the result equals shaping at that width; `text_cache_misses_when_shaping_inputs_change` now expects the width change to re-wrap in place.

Every event-loop turn asked each component instance's script context for its next task deadline (`ScriptContext::next_task_deadline`, 8% self in a near-idle window), and SCTK's `OutputState::info` copied the whole output description for each `output_logical_size` call. A process-wide task-schedule revision (bumped by every queue change and by dropping a non-empty queue) lets a component keep its earliest deadline; output logical sizes are cached until the next output event.

`live_scroll_resize_load` Settings window resize, release GPU, load average 8.4–8.6: 15.4–18.5 ms per frame with 40–44 presents on the previous build; 12.38–12.52 ms with 48–49 presents after. Layout stage 2.65–2.71 ms, text shaping 0.04–0.05 ms per frame. The render crate's tests ran with a local type annotation on another lane's `rounded_damage.rs` (restored); `tooltip_chrome_is_drawn_inside_painter_layer` and `tooltip_geometry_uses_the_configured_font_family` fail with or without this change.

## 2026-12-10 — Typing no longer rebuilds the surface

Every text edit called `invalidate(TEXT_RELAYOUT)`, and `TEXT` requires a tree rebuild, so each keystroke in any input rebuilt, restyled, laid out and re-indexed the whole surface (the Glass dock with its launcher: 551 nodes, 1,103 style resolutions, 3,773 validation visits per key). An edit now raises the same flags without `TEXT` on the retained path: the scoped annotation already re-projects changed `input_values`, and the `oninput` handler's state goes through the binding patch path. `launcher_search_filters_without_rebuilding_the_tree` asserts a keystroke records no `TreeBuild` and the list still filters; the two invalidation tests that pinned the rebuild now assert the retained path.

The app launcher rebuilt each row from the `mesh.apps` proxy (six proxied field reads and up to three `t()` calls per app) on every keystroke. Rows are now built once per apps update into a local catalog with lowercased names, and the query effect only filters it.

`launcher_typing_profile` (ignored; glass-dock, 300 installed apps, launcher open, one theme and one retained 1920×180 buffer, release), per keystroke for the query "applic 21":

| | list unchanged (300) | 300 → 0 | empty list |
| --- | --- | --- | --- |
| rebuild per edit, either launcher script | 33.5–55.3 ms | 17.8–20.7 ms | 6.8–8.8 ms |
| retained edit, previous launcher script | 6.8–9.1 ms | 14.3–19.3 ms | 3.7–5.5 ms |
| retained edit, catalog launcher script | 4.3–8.4 ms | 14.9–15.4 ms | 1.9–3.2 ms |

The shared test `paint`/`theme` helpers compose a theme and allocate a full buffer per call (37% of samples in an earlier profile), so the profile keeps its own. Remaining per-keystroke costs: `sync_state_from_lua` converts every compound global (the 300-row `filtered` table) to JSON on every sync, and a structural list change still takes the rebuild path.

## 2026-12-10 — One Lua table per loop iteration

Template expressions in a `{#for}` body converted the loop item (a JSON object) to a fresh Lua table for every expression. `FrontendCompositionResolver::evaluate_template_expression_in` now receives the iteration's shared `TemplateLocals`; the runtime keeps one read-only Lua table per binding layer (indexing its enclosing layer's table) in the script context, bounded at 4096 layers and holding each layer's `Arc` so an address is not reused. Expressions that name no loop binding keep the per-source result cache.

`launcher_typing_profile` with `MESH_TYPING_QUERY=z MESH_TYPING_ROUNDS=80` (300-row list rebuilt and cleared repeatedly), perf children share: `evaluate_template_expression` 14.2% → 8.7%, `build_element_node` 31.8% → 27.3%; building the layer tables costs 2.7%. Keystroke totals are within noise at load average 10 (300 → 0: 14.4–15.2 ms against 14.9–15.4 ms); the gain is on rebuilds that create rows.

## 2026-12-10 — Shared Luau bytecode for component sources

Mounting a component instance compiled its Luau source with `luau_compile` every time (6.6% of samples in `settings_page_switch_profile`, where each page component mounts when opened). Sources now compile once per process with the realm's compiler options (`policy::sandbox_compiler`, also what `set_compiler` installs) and load as binary chunks with the same name and environment; a source that does not compile loads as text so its syntax error keeps the chunk name. Bounded at 512 sources.

`settings_page_switch_profile` (ignored; Settings with the audio/network fixture, 1100×900 CPU raster, 17 pages, release, load average 11–18), same build with the cache switched off by a temporary variable: first opens of all 17 pages total 316–326 ms without, 276–278 ms with (slowest page 46–48 → 38 ms); second opens 7–21 ms either way. An earlier run of this profile at load average ~24 read 40–330 ms per page; that was the machine, not the shell.

## 2026-12-10 — Idle: watch-set sort, unchanged table globals skip conversion

A 60 s `live_idle_load` profile (Glass, 9999 Hz, DWARF, steady state after boot) put 12% of shell-thread samples in `reconcile_file_watcher`: every 2 s it rebuilds the watched path list and sorted it with `Path`'s component-wise order. `WatchSet::new` now sorts and dedups by raw bytes (only equality with the previous set matters): 6.4% after.

`sync_state_from_lua` converted every table global to JSON after every handler, effect and task, because a table can change in place (8% of idle samples, 8% of `launcher_typing_profile`). Each table global's contents are now fingerprinted by an allocation-free walk; an unchanged fingerprint skips the conversion. Edits through aliases still change the fingerprint (`table_globals_sync_in_place_edits_and_skip_untouched_tables`).

`live_idle_load` 60 s, load average 8–12: shell thread 7.8–8.7 ms/s before (process 21–25 ms/s); 6.3–7.5 ms/s after (process 20.3–21.2 ms/s). `launcher_typing_profile` keystrokes over an unchanged 300-row list: 4.3–8.4 → 3.2–5.5 ms.

## 2026-12-10 — Idle surfaces stop waking every second

Four Glass components ran a one-second `task.sleep` loop forever and only did work inside it while media played or recording ran (dashboard player, desktop media card, bar music panel, bar recorder). Each wake resumed a coroutine, synced the instance's state and checked the frame. The loops now start from the effect that sees playback or recording begin and end when it stops.

`live_idle_load` 60 s (Glass, no playback), load average 5.6–7.8: shell thread 6.3–7.5 ms/s before, 5.0–5.5 ms/s after; process 17.8–21.5 ms/s. `invalidation::profiling::phase98_pixel_equivalence_backend_update` failed once in a full parallel run (navigation-bar, untouched here) and passed alone three times and in four group runs.

## 2026-12-10 — Fewer helper processes at idle: Wi-Fi scan noise, MPRIS safety poll

Per-thread samples of a 60 s idle Glass shell (perf, 999 Hz, steady state) put `nmcli` and its `gdbus` threads at 40% of all process samples, the shell thread at 23%, cava 10%, `hyprctl` 6%, `pgrep` 3%, `playerctl` 3%. `strace -f -e execve` over the same window counted 17 `nmcli` (four full five-call refreshes), 6 `playerctl` and 6 `pgrep` starts per minute.

- `nmcli-network-details` treated NetworkManager's `LastScan` stamp (each background scan) and `Bitrate` drift as real changes and re-read everything; they are now scan-list noise like `Strength`.
- `mpris-media` sampled `playerctl` every 10 s while nothing played even with both `--follow` streams running; it now samples every 60 s while both streams are live and returns to 10 s when one closes (`bundled_mpris_idles_on_its_follow_streams`).

Starts per idle minute after: `nmcli` 5, `playerctl` 1 (`pgrep` 6 unchanged). The CPU runs taken after this were disturbed by desktop activity on the shared compositor (the bar rendered 2.2/s instead of 1.1/s, with `hyprctl` and `wpctl` starts from window and volume events), so this entry claims the process counts only.

## 2026-12-10 — Clock ticks skip element-metric publication

Element metrics (`refs`, and `elements` when a script reads them) were rebuilt whenever the retained diff reported any attribute change: a whole-tree walk, a JSON snapshot per published node and a fingerprint of the maps. On the Glass bar's clock tick that was 96 of 315 `paint_pass` samples (30%) in a 60 s idle profile. A frame whose only changes are attributes of leaves that the last publication did not include (and that moved nothing) now keeps the published metrics. A referenced node's own attribute change still republishes (`refs_follow_their_own_attributes_across_unrelated_text_changes`).

`live_idle_load` 60 s, load average 9–10, with desktop activity in the shared session: the bar's `total_surface_render` per render 2.44–2.96 ms (2.6–2.9 ms on previous builds). Shell-thread totals (7.8–9.2 ms/s) followed the activity (the dock rendered 0.57/s in one run, the bar 2.2/s in two), not this change.

## 2026-12-10 — Watch-set safety reconcile every 10 s while the watcher is healthy

After the byte-order sort, `reconcile_file_watcher` was still ~4% of idle shell-thread samples: it re-derived every watched path every 2 s while the inotify watcher was healthy. Graph, profile and theme commits reconcile the set themselves, so with a healthy watcher the timer now runs every 10 s (1 s without one, unchanged); theme, settings and frontend metadata checks keep their 2 s deadline. Shell `watch`/`reload` tests: 22 passed. The reconcile now runs a fifth as often; no separate CPU run, since idle runs on the shared desktop vary more than this.

## 2026-12-10 — No open-popover tree walk while nothing waits on it

Every frame walked the whole tree for an open popover (`contains_open_popover`, 2.6% of shell-thread samples in `live_glass_replay`'s dock-hover window) only to decide whether to forget a popover's return-focus target. The walk now runs only while such a target is held. Two `live_glass_replay` runs at load average 10 read dock hover 1.82 and 5.43 ms per frame (clock 1.94 and 6.31 ms); the spread is the machine, so this entry claims the removed walk only. Runtime lib with `MESH_VERIFY_RETAINED=1`: 810 passed, the 3 pre-existing failures.

## 2026-12-10 — Wi-Fi scan list over D-Bus

`nmcli-network-details` read the scan list by starting `nmcli` (tens of milliseconds of CPU plus its own `gdbus` threads per start; together 40% of an idle shell's process samples before the noise fix). It now reads the Wi-Fi devices' access points through `mesh.dbus_call` (`GetAll` on the manager, each device and each access point, over the shared system connection), with the same security labels, channels and de-duplication; `nmcli` remains for saved connections, device details and as the fallback when the bus read fails. The module declares the four NetworkManager `dbus.read` grants, added to `config/module.json`. `network_details_reads_access_points_from_the_bus_without_nmcli`; `live_network_details_bus_scan_matches_nmcli` (ignored) compared the live list with `nmcli` on this machine.

`config/module.json` also now grants `@mesh/power-profiles-daemon` the `dbus.call` capability its D-Bus provider declares (the `powerprofilesctl` grants it no longer uses were removed); without it the provider's reads were denied.

## 2026-12-10 — Hyprland input options over the request socket

An `execve` trace of an idle Glass shell showed `hyprland-input` starting `hyprctl getoption` six times per refresh (once per option). It already holds `net.socket` and subscribes to Hyprland's event socket; option reads now go to the request socket beside it (`j/getoption <name>`, byte-identical to `hyprctl getoption -j`), with `hyprctl` as the fallback. Remaining idle starts per minute in that trace (no `nmcli` after the D-Bus scan change): `hyprctl` from `hyprland-display` (`monitors`, `hyprsunset`) and `eval`s, `pgrep` 6, `wpctl` 5 (volume events). `bundled_hyprland_input_preserves_signed_pointer_speed_steps`, `live_settings_providers_idle_on_host_events` pass.
- Same day, `hyprland-display`: the monitor list is read from the request socket (`j/monitors`, same names and order as `hyprctl monitors -j` on this machine) with `hyprctl` as the fallback; `hyprsunset` and `eval` still use `hyprctl`. `live_settings_providers_idle_on_host_events` passes.

## 2026-12-10 — Scroll-content nodes reuse their GPU recordings at a fixed offset

The scene node cache skipped every node inside scroll content (`in_scroll_content`), so a surface whose content sits in a scroll view (all of Settings) re-recorded every visible node, text glyph by glyph, on each frame: its open animation, hovers, ticks. Scroll content draws under its offset's translation, so a recording is valid only at the offset it was made at; the cache key now carries that translation (`NodePaintKey::origin`, zero for nodes outside scroll content), and nodes under a non-translation transform keep drawing uncached. Scrolling itself still re-records, as before. `scene_cache_preserves_effects_scroll_and_tooltip_inputs` (scroll offsets 0, 12.5, 42, 0 with cached/uncached pixel parity) passes; render lib 460 passed with the 2 pre-existing tooltip failures; runtime lib 810 passed with the 3 pre-existing failures.

`live_glass_replay` `settings_open` (8 frames of the opening animation), GPU, release: 9.12 ms per frame (paint the largest share, glyph drawing 8.5% of samples) at load average 15; 3.96–4.08 ms after (paint 3.07–3.29 ms) at load average 17–19. `settings_scroll` unchanged: 0.94–1.08 ms.

## 2026-12-10 — Hidden windows are prewarmed too

The idle prewarm painted only never-shown hidden layer surfaces, so the Settings window (an xdg toplevel) opened cold: its first frame shaped all its text and recorded every node. Window surfaces are now prewarmed the same way, at their requested size. `live_glass_replay` `settings_open` first frame (new per-window `first-frame` stage line under `MESH_REPLAY_FRAMES`): 40.7 ms (paint traversal 30–33, text shaping 5.0) and 18.6 ms before; 24.0 ms and 13.9 ms after (text shaping 0.4–0.5, the tree restyled instead of built). Later frames 1.4–3.2 ms. Shell `prewarm`/`window`/`show`/`hide` tests: 27 passed. Full shell lib (4 threads): 461 passed, 3 failed — `load_frontend_components_respects_disabled_debug_inspector` and `material_profile_switch_retires_its_roots_and_restores_them` fail on the current `config/module.json` (debug inspector enabled; no `@mesh/proc-system` grant) and `compositor_geometry_matches_the_live_provider_output_process_and_layer_namespace` passes alone. `live_glass_replay` still ends on the known dock visit-envelope assertion.

The remaining first-frame cost is recording the GPU scene: the prewarm's node recordings belong to its own discarded canvas.
- Same day, rejected: handing the prewarm canvas's GPU node recordings to the surface's first real canvas. Settings' first shown frame read 15.5 and 21.2 ms with it (13.9–24.0 without); paint traversal still recorded every node. The node cache drops all entries whenever any asynchronous resource completes (`SceneNodeCache::sync_resources`), and icons complete between the prewarm and the first show. Reverted.

## 2026-12-10 — Effects no longer re-run when an unrelated table global is replaced

Every reactive effect depended on every table-valued global of its component, because a script can mutate a table in place through a reference it took earlier, without reading the global. So the launcher's filter effect assigning a new `filtered` table re-ran its catalog effect on every structural keystroke (all 300 rows rebuilt through the `mesh.apps` proxy; `run_reactive_effects` 18.7% and `service_payload_field` 7% of samples). A table global an effect did not read through its environment is now an input only while it holds the same Lua table as when the effect ran: an in-place edit still re-runs the effect, a replacement (a table no earlier reference can point at) does not. Globals the effect does read keep full sensitivity. `replacing_an_unread_table_leaves_effects_alone_but_in_place_edits_rerun_them`. The launcher's catalog effect also no longer reads the counter it publishes (`catalog_revision`).

`launcher_typing_profile` (300 apps, release): 300 → 0 keystroke 14.4–21.0 ms before, 9.3–10.3 ms after; unchanged-list keystrokes 4.3–5.5 → 3.1–3.7 ms. Scripting lib 457 passed; runtime lib 809 passed with the 3 pre-existing failures and the intermittent `liquid_glass_launcher_keeps_results_viewport_with_many_apps` (passed alone four times and in its group).

## 2026-12-10 — Correction: window prewarm reverted for its memory

The "Hidden windows are prewarmed too" entry above traded memory it did not measure. `live_idle_load` (Glass, 20 s, release), heap in use / VmRSS, three runs each with a temporary switch: window and layer prewarm 284.8–288.7 MiB / 587–600 MiB; no prewarm 239.2–244.7 MiB / 477–479 MiB. Prewarming the Settings window kept ~45 MiB of heap and ~110 MiB of RSS to save ~5–20 ms on its first frame. Reverted to layer surfaces only: 246.6–249.8 MiB / 500.6–502.0 MiB, so the layer prewarm itself costs ~22 MiB RSS. This is also the startup-only memory the profile-switch gate showed; its backlog line now points here.

## 2026-12-10 — Wallpaper mipmaps only while a reduced copy is drawn

The decoded backdrop kept a full mipmap chain for its lifetime (12.3 MiB for a 3840×2400 wallpaper in heaptrack). Only the prepared, cover-fit copies read it, once per output size and blur radius; `draw_plain` samples the source directly only when it is within 20% of the output, where Skia builds any levels it needs itself. The chain is now built for the duration of drawing a prepared copy and dropped, so the copies are drawn from the same levels as before. Render lib: 460 passed, the 2 pre-existing tooltip failures (backdrop tests included).

`live_idle_load` (Glass, 20 s, release), heap in use / VmRSS, three runs: 243.9–251.4 MiB / 496–512 MiB before; 234.6–238.3 MiB / 490–496 MiB after.

## 2026-12-10 — Small backdrop blur radii share prepared wallpaper copies

Each distinct backdrop blur radius kept its own output-sized prepared wallpaper copy (~21 MiB at 3840×2400 class outputs, two outputs). The Glass profile's materials use 0.8, 1.0, 1.2 and 1.6 px, so pills, the dock, cards and panels held separate copies of visually indistinguishable blurs. Below 4 px the prepared-copy key now rounds to half pixels (`prepared_blur_tenths`) and the copy is drawn with the rounded radius, so the result does not depend on which pane asked first; 0.8/1.0/1.2 share the 1.0 copy and 1.6 uses 1.5. Larger radii keep tenth-pixel keys. `small_blur_radii_share_a_prepared_copy`; render lib 461 passed (2 pre-existing tooltip failures); shell backdrop and glass filters pass.

`live_idle_load` (Glass, 20 s, release), heap in use / VmRSS, three runs: 234.6–238.3 MiB / 490–496 MiB before; 193.9–194.4 MiB / 452.8–458.6 MiB after.

## 2026-12-10 — Wallpaper decoded pixels released once the shell is idle

The backdrop source kept the wallpaper decoded at native size for its lifetime (37 MiB for 3840×2400) although, on outputs smaller than 5/6 of it, only the prepared cover-fit copies read it, and every copy the visible and prewarmed surfaces need is built at startup or during idle prewarm. The source now keeps the encoded file (0.9 MiB for the Glass JPEG) and its decoded pixels until the shell's idle heap reclaim, which runs 2 s after startup and after the last prewarm paint; a later cache miss (new output size, new blur radius) decodes the same bytes again with the same decoder. Pixels drawn directly each frame (wallpaper within 20% of the output, or exactly output-sized and unblurred) are never released. `released_source_pixels_decode_again_to_the_same_copies` checks byte-identical copies across a release; render lib 462 passed with the 2 pre-existing tooltip failures.

`live_idle_load` (Glass, 20 s, release), heap in use / VmRSS, three runs: 193.9–194.4 MiB / 452.8–458.6 MiB before; 160.4–163.9 MiB / 415.2–427.4 MiB after. `live_glass_replay` open frames afterwards: dashboard ≤ 16.1 ms, Settings ≤ 15.5 ms (earlier 14–24 ms), so no re-decode lands on a panel open.

## 2026-12-10 — Element refs ignore ancestors' content-derived accessible names

The retained ATTRIBUTES flag also covers each node's accessibility projection, and a container without an explicit label takes its accessible name from the text inside it. So every Glass bar clock tick marked all ancestors of the seconds digit dirty (row, cluster, surface root, the `glassCalendar` button), and the attributes-only skip republished all 40 referenced element snapshots every second (`collect_element_metrics`, `hash_json_map` and the shared-value write were ~30% of the bar's idle render samples). The last publication now records, per published node, a hash of the inputs its snapshot takes besides geometry, scroll and state (attributes and `bind:this`); an attributes-only frame republishes only if a dirty published node's hash changed. `text_inside_a_referenced_container_does_not_republish_refs`; runtime lib 811 passed with the 3 pre-existing failures.

`live_idle_load` (Glass, 30 s, unprofiled, release), three alternating runs each: shell thread 3.67–4.00 → 3.33 ms/s; process 7.7–8.7 → 8.0–8.3 ms/s (overlapping).

## 2026-12-10 — Retired widget trees and frames are freed off the UI thread

A structural frame replaces the retained tree and the published `FrontendFrame`; freeing the previous ones was ~25% of samples on a launcher keystroke that narrows 300 results to 111 (`drop_glue::<WidgetNode>` 582, `FrontendFrame` 216 of 4,333 samples). `deferred_drop::defer_drop` hands them to a bounded worker thread (`mesh-frame-drop`, 32 queued values; a full queue drops in place). Runtime lib 811 passed with the 3 pre-existing failures.

`launcher_typing_profile` (`MESH_TYPING_QUERY="n 2"`, 300 apps, release, four alternating runs on one binary with a temporary inline-drop switch): 300 → 111 keystroke 28.3–29.6 ms inline, 25.1–28.4 ms deferred; unchanged-list keystrokes 3.7–6.2 ms both ways. Smaller than the sample share suggested: the allocator work partly moves with it.

Same profile, for the backlog: the rest of that keystroke is Lua state sync (`sync_state_from_lua` 18%, of which `lua_value_fingerprint` walks 11%), the child-surface cache walk (13%) and accessibility normalization (4%). The launcher list is not on the keyed patch path (its rows contain `{#if}` and handler calls), so row reuse needs a runtime-owned row memo passed to the compiler through `FrontendCompositionResolver`; the default `applic 21` query never shrinks to 21 rows (300 → 0), so its 10 ms keystroke has no survivors to reuse.

## 2026-12-10 — Backend VM memory: GC pacing kept, Luau page size rejected

A provider VM holds ~60 KB of live Luau objects but 0.49–0.85 MB from Luau's allocator: each of ~36 size classes opens its own 16/32 KiB page on first use and keeps it. Provider VMs now run a GC goal of 125 and step multiplier 400 (Luau defaults 200/200) and one full collection after `start(self)`. All 29 shipped providers loaded with their grants, 13 read-only ones polled 40 rounds against the live session (`report_bundled_backend_vm_memory`, ignored; `MESH_BACKEND_VM_DEFAULT_GC=1` restores default pacing), summed `used_memory`: loaded 20.07 → 19.67 MB; after polls 22.83–23.22 → 20.44–20.75 MB (7 runs); process CPU over the run 1.72–1.88 s vs 1.79–2.17 s (overlapping, machine loaded). Scripting lib 457 passed; backend crate 47 passed.

Rejected: full GC alone (23.22 → 22.60 MB; pages free only when empty); compiler debug level 0 (−33 KB per VM, loses error line numbers); smaller stdlib (6 KB per VM); sharing preludes (shipped backends use no `require`); one shared VM (breaks per-provider budgets and threads). Smaller Luau pages (bare VMs, 29 scripts): 16K/32K 19.34 MB requested / 8.72 MB RSS; 8K/16K 10.13 / 7.89; 4K/8K 5.72 / 5.78; 2K/4K 3.81 / 4.03. The constants are hard-coded in `luau/VM/src/lmem.cpp` with no define, so this needs a patched `luau0-src`; ~3 MB RSS is not worth carrying a fork.

## 2026-12-11 — Table-global fingerprints walk the Luau stack directly

`sync_state_from_lua` fingerprints every table global after each handler and effect, so the launcher walks its 300-row `filtered` list twice per keystroke (`lua_value_fingerprint` was 11% of `launcher_typing_profile` samples). The walk used `Table::for_each`, which creates and drops an mlua reference per key and value, and SipHash. It now iterates with `lua_next` inside `Lua::exec_raw` and hashes with a fixed-seed ahash. Each table also hashes its border and metatable, which decide `from_value`'s array encoding, and buffers hash their bytes (previously their pointer, which missed in-place buffer writes). A frozen table whose nested tables are all frozen cannot change, so its fingerprint is cached in a weak-keyed registry table; this relies on the host never clearing a readonly flag. In-place edits through nested tables, aliased globals and local aliases still sync (`nested_and_shared_table_edits_sync_every_global_that_reaches_them`, `frozen_tables_skip_rewalks_but_still_sync_replacements_and_mutable_children`, `table_fingerprints_follow_converted_content`). Scripting lib 463 passed.

`launcher_rows_fingerprint_workload` (release, ignored; 300 rows × 6 fields, 2,000 walks × 5): 307–324 → 73–80 µs per walk; 19–22 µs for a fresh list of cached frozen rows. `launcher_typing_profile` (`MESH_TYPING_QUERY="n 2"`, 6 rounds, four alternating runs of back-to-back builds differing only in the fingerprint): input stage 1.1–1.9 → 0.7–1.5 ms on unchanged-list keystrokes; their total median 4.3–4.7 → 3.8–4.2 ms; the 300 → 111 keystroke (23.6–35.0 ms) unchanged within noise. Rejected (reasoned): walking only globals the handler read (a local or upvalue alias reaches the same rows); detecting writes from table length/layout or a metatable barrier (overwrites invisible; `rawset`/`table.insert` bypass metamethods); a combined convert-and-hash pass (must reproduce mlua's conversion rules).
Freezing the launcher's catalog rows and `filtered` list so sync can reuse cached fingerprints made no measurable difference after this change (same `launcher_typing_profile`, three alternating runs, load average ~9.5: unchanged-list keystrokes 3.7–5.1 ms plain vs 4.4–4.6 ms frozen; 300 → 111 26.9–32.3 vs 26.7–29.4 ms); the module stays unfrozen.

## 2026-12-11 — Popover padding skips covered clips; child-surface cache stops indexing descendants

On structural launcher frames `ChildSurfaceCache::update` walked the whole popover subtree twice: once to list each descendant as a dependency (`evaluate::descendants`) and once for `popover_content_padding`'s shadow/filter bounds; its rebuild also allocated a names vector per node, which the next rebuild freed. The padding walk (`widget_subtree_visual_bounds_skipping_covered_clips`) now skips a child whose paint clip the bounds already contain, since every bound beneath it is intersected with that clip; it never skips a node that is or contains `position: fixed` (tracked by the cache, which rebuilds when a dirty node's fixed state changes). Whole-subtree dependencies are matched against the dirty node's ancestors while its path is followed instead of indexing every descendant. The rebuild records reference names in an allocation-free first-holder map and keeps only popover anchor references; a dirty node forces a rebuild only when its names could change which node one of those resolves to. Equivalence with the full walk: `child_surface/cache/tests.rs` (clipped rows with equal visits at 16 and 1024 rows, fixed toggles without a structural change, shadow changes outside the clip, five reference changes). Runtime lib 804 passed with the 3 pre-existing failures (`--skip live_`); render lib 462 passed with the 2 pre-existing tooltip failures.

`launcher_typing_profile` (release, `MESH_TYPING_QUERY="n 2"`, 6 rounds, five alternating runs; the earlier binary also differs in other lanes' code): child-surface node visits 2731 → 627 on unchanged-list keystrokes and 1904 → 538 on 300 → 111; padding visits ~12 per popover. Samples under `ChildSurfaceCache::update` 60/3027 (2.0%) → 15/3320 (0.45%). Keystrokes [n, space, 2]: 4.78–6.14 / 4.59–5.99 / 28.61–30.04 → 4.02–5.04 / 3.63–4.43 / 25.18–29.10 ms. Rejected (reasoned): retained display-list bounds or coverage (integer, surface-clipped; the popup target is offset by the padding itself); per-node memoized subtree bounds (every remaining row moves); shared-children pointer checks (layout write-back copies them); scanning skipped subtrees for fixed nodes (a full walk); incremental structural updates (would rely on the dirty set naming every inserted node).

## 2026-12-11 — Demand-driven providers, stages 0–1

Template service reads are now foreground (they hold demand only while their surface is visible); effect, task, handler and top-level reads are background and hold it while hidden. The shell aggregates demand per interface (visible template reads, background reads, event subscriptions, components without a summary, core pins for `mesh.surface-geometry` and `mesh.audio`), raising it at once and dropping it after 10 s, and delivers it over a watch channel to providers whose `implements[]` entry declares `"demand": "consumers"`. Their poll tick stops while idle; `on_demand(self, active)` closes or reopens their own sources and a rising edge polls at once; `mesh.service.has_consumers()` reads the current value. Commands, optimistic state, supervision, quarantine and capability checks are unchanged; providers that do not opt in always read `true`. Opted in: nmcli-network-details, timedatectl-time (both skip start work and close their D-Bus subscription while idle), proc-system (resets rate baselines on idle), sysfs-hardware, device-info, wallpaper-directory. Design: `.planning/todos/pending/2026-12-10-demand-driven-providers.md` (stage 2, lazy start, not built).

Tests: backend 52 passed (5 new: no poll or refresh without consumers, one refresh when consumers arrive, commands while idle, hook failure without poll strikes, opt-out unaffected); scripting read-origin tests pass; module 382 passed with `shipped_glass_material_resolves_and_paints_under_every_theme_mode` failing on glass token values outside this change; LSP 142 passed; shell lib (`--features gpu --skip live_`) 453 passed with `load_frontend_components_respects_disabled_debug_inspector` (module graph, not touched here) and `material_profile_switch_retires_its_roots_and_restores_them` failing. The latter was another lane's proc-system manifest gaining five `/sys/class/drm` reads without grants in `config/module.json`, which rejected the provider in every profile using it; the grants were added and the test passes.

Offline, from provider schedules, per minute idle vs with consumers: proc-system 0 vs 30 polls (9–12 /proc and /sys reads each) plus 2 `df`; sysfs-hardware 0 vs 2 polls and 4 helper runs; device-info 0 vs 2 polls and ~2.5 helper runs; wallpaper-directory 0 vs 1 `sh`/`find`; timedatectl-time 0 vs 1 `timedatectl` plus one per signal; nmcli-network-details 0 vs a 60 s refresh (4 `nmcli` plus 3 + N D-Bus calls), change-triggered refreshes and its NetworkManager subscription. Not measured live. In the Glass profile little goes idle yet: glass-dashboard (`mesh.system` in effects in `main.mesh` and `stats.mesh`), glass-wallpapers (`mesh.wallpapers`) and the Settings `prefs-page` effect (`mesh.time`, plus network-details, hardware and device once those pages were visited) read in effects, which hold demand while hidden, and recorded reads never expire.

## 2026-12-11 — Wrapping grids are windowed; the launcher's narrowing keystroke drops from 25–29 ms to 8–12 ms

Automatic windowing (`virtual_list.rs`, `build_for_children`) skipped the launcher grid: it is a wrapping row, and the driver only knew one-axis lists, so it built every match. Four changes:

- **Grids window by whole lines.** A wrapping row of same-sized items inside a vertical scroller measures its column count and line pitch from layout and builds only the lines near the viewport; spacers are full-width lines. `VirtualRange.columns` records the column count, so the compiler derives line spacers for any list length: filtering changes the length without a second build in the same frame (the first version rebuilt twice: `tree_build` n=2, 9.3 ms).
- **The window shrinks on first measurement.** The unmeasured first build (up to 240 items, sized to the surface) used to stay built until the user scrolled. Once the item size is measured, the window becomes the visible items plus overscan; that rebuild was due anyway to record the size.
- **The driver finds lists that appear in narrow rebuilds.** It ran only on full rebuilds and non-paint frames, so the launcher, built when its popover opened, was never measured. It now also runs on frames that add or remove nodes, and on paint-only frames while a list is unmeasured. A recorded window also syncs the component memo's runtime generation, which the memo otherwise reused for lists inside child components.
- **Theme default variables are checked once per inherited map.** Each node re-inserted its tag's default custom properties (the module's family tokens) and paid a SipHash lookup per token, though its parent's map already held them. The defaults now remember the last inherited map found to hold them all and skip the loop for nodes inheriting that map.

`launcher_typing_profile` (release, glass-dock, 300 installed apps, `MESH_TYPING_QUERY="n 2"`, 6 rounds, load average 7–9), keystrokes [n, space, 2], alternating runs across three sessions:

| Binary (ranges over all runs: nine for before, six for the others) | n | space | 2 (300 → 111) | Cells built |
| --- | --- | --- | --- | --- |
| before | 3.49–4.98 | 3.52–4.74 | 24.64–28.82 | 111 |
| grid + shrink + memo sync | 2.17–3.01 | 2.04–4.25 | 17.52–23.64 | 20 |
| + default-variable memo | 2.25–4.10 | 2.06–2.79 | 15.73–18.39 | 20 |
| + column-aware spacers | 2.15–2.64 | 2.04–2.50 | 8.21–11.88 | 20 |

Stage split of the 300 → 111 keystroke after (`MESH_TYPING_STAGES=1`): input 0.9 ms, `tree_build` 3.7 ms (the Launcher's 20 cells 2.3 ms, the rest of the dock 1.4 ms), restyle 0.7 ms, paint 1.4 ms, layout 0.4 ms.

`glass_first_open_profile` is unchanged (p50 3.2–3.9 vs 3.4–3.7 ms at 150 and 600 apps): the closed launcher builds no rows, so first open does not scale with the app count.

Rejected: reading `{#for}` reference paths such as `app.name` from the iteration's JSON in Rust instead of calling Luau. A parity test matched the runtime for integers, integral and fractional floats, nested tables, arrays, nulls and missing fields, but the 300 → 111 keystroke stayed within noise (8.21–11.88 ms with Luau, 7.92–8.29 ms without; Launcher `tree_build` 2.3 vs 2.5 ms). Per-cell cost is elsewhere.

Tests: `large_wrapping_grid_is_windowed_by_whole_lines`; `first_build_of_a_long_list_covers_a_tall_surface` and `an_unmeasured_list_infers_its_item_size_and_window` now expect the shrunk window. Elements 366, frontend 109 and scripting 463 passed; runtime 818 passed with the 3 pre-existing failures.

## 2026-12-11 — Dashboard spectrum frames: the scrim iris moves above the panel (13.4 → 0.7 ms)

A wide sweep of the release frame-cost profiles found `glass_dashboard_spectrum_profile` at 13.2–13.6 ms mean per frame (three runs; 11.3 ms of it primitive paint), against 2.3–2.8 ms in earlier entries. The cause was the scrim iris added earlier today (b203a92b): an outline around a panel-shaped hollow, drawn beneath the panel. The panel's `backdrop-filter` reads about 27 px past its edge, where the ring paints, so `compute_backdrop_regions` marked its input as varying and every spectrum update damaged the whole panel and its shadow (1226×743 instead of 237×44), repainting the ring and the backdrop. With the outline removed the frame was 0.73 ms.

The iris now draws above the panel with `pointer-events: none`. Its hollow matches the panel, so it never covers it at rest, and the panel's backdrop reads nothing varying. `glass_dashboard_spectrum_profile` (release, 1920×1080, 120 frames): 13.2–13.6 → 0.72–0.77 ms mean, two runs.

Rejected: shortcuts in `rounded/large.rs` for very wide rings (skip 128 px tiles inside the hollow, fill fully covered tiles without a mask, skip sampling the outer edge inside it, split tiles across the hollow's edge down to 16–64 px). With the iris under the panel they cut the frame only to 7.2–8.0 ms. With it above, no shipped workload draws a large ring at a translate-only transform: `d9_glass_dashboard_open` p50 15.6–17.3 ms without them, 15.3–18.6 ms with them (three alternating runs). Not kept.

`d9_glass_dashboard_open` now checks for painted pixels after the entrance has run; its first frame starts from transparent. A type annotation in `painter/tests/skia/rounded_damage.rs` fixes the `mesh-core-render` lib tests, which did not compile without the `renderer-gpu` feature.

## 2026-12-11 — Rejected: restyling instead of rebuilding on a theme switch

`theme_switch_frame_cost_profile` spends 12.8 ms of a 25.9 ms first paint in `tree_build`, because `theme_changed` drops every retained cache and rebuilds the tree. A variant that kept the tree, cleared only the theme-dependent caches (component memo, transitions, keyframe rules, text metrics) and invalidated `STYLE_RELAYOUT` with the interaction snapshot cleared, as a container-query flip does, painted stale colors: `real_navigation_bar_repaints_existing_transition_state_when_theme_changes_back_to_dark` failed, and a new check (the real Settings surface switched from material dark to light, compared with one built on light) saw no pixel change at all. The flat restyle pass resolves `prop()` from the surface root's props only and does not re-resolve embedded components' module theme layers, which only a build does. Reverted; the backlog item records the prerequisite.

## 2026-12-11 — Published frames reuse the observation summary and diagnostics

Every published `FrontendFrame` rebuilt its `ServiceObservationSummary` (walking every embedded runtime into hash sets and sorted string vectors) and cloned and sorted every diagnostic issue, including on scroll and animation ticks where neither changed. Both are now cached: the summary by `service_observation_token`, which the shell already uses to detect observation changes, and the issues by the new `Diagnostics::generation`, which every record or resolve advances. The token itself still walks the runtimes, without allocating.

Release, three alternating runs: `glass_dock_hover_animation_profile` run 1 mean 1.754–1.812 → 1.690–1.737 ms (p50 1.472–1.559 → 1.399–1.488 ms); `navigation_hover_profile` step p50 0.484–0.522 → 0.461–0.501 ms; `keyframe_animation_frame_profile` at 100 nodes 1255–1390 → 1285–1356 µs per frame (noise). Runtime lib 817 passed with the 3 pre-existing failures; diagnostics lib 14 passed.

## 2026-12-12 — Idle monitors and the spectrum helper follow provider demand

The seven additional opt-ins are wpctl-audio-devices, hyprland-display, hyprland-input, bluetoothctl-bluetooth, power-profiles-daemon, hyprland-keybinds and cava-visualizer. Display and input still restore stored preferences at startup. Bluetooth scans requested by a command retain their own bounded lifetime. Stopping cava clears its bars. The host now supplies the stream id as the trailing argument to batch, line and close hooks. Those providers, nmcli-network-details and timedatectl-time ignore events from replaced handles, including a delayed close for a stream with the same program.

Release (LTO off, 16 codegen units), temporary `provider_idle_fixture`, 3 runs per revision with the same scripting test binary, 82094cfd module sources versus the working tree. Each run started those nine scripts with consumers and dropped demand, then replayed one minute of scheduled ticks for providers not gated by their manifest. No unsolicited signals. Mock source registrations succeeded, shell lookups returned a fake path, other host reads failed. Open sources minus close requests went from 6–6 to 0–0. Calls to exec, socket_request and dbus_call after the drop went from 9–9 to 0–0. This counts provider operations in the absence of demand. It does not measure live Glass demand, CPU or memory.

`bundled_demand_sources_close_and_reopen_without_accepting_stale_events` covers three cycles per provider including idle startup, late records and resumed reads. All 160 backend tests passed on two threads and all 466 scripting tests passed serially with TMPDIR=/dev/shm. A longer temporary path exceeded SUN_LEN in the socket test, and one two-thread scripting run failed the shared VM reclamation threshold.

## 2026-12-12 — Unchanged observations and scoped service reads

Release, LTO off, 16 codegen units, three samples each. In
`service_observation_token_profile` (Settings Appearance, 14 embedded runtimes,
10,000 checks without writes), token time went from 26.33–27.32 ms to
0.033–0.052 ms. This measures the cache hit path only. A process-wide revision
invalidates cached fingerprints on first tracked service, new read origin,
subscription changes and clears. Runtime membership changes reset the local
cache. Invalidations elsewhere can cause a redundant walk but leave a matching
fingerprint unchanged, so the shell still uses its existing index.

`template_read_scope_profile` evaluates a compiled Luau loop binding 10,000
times with eight fields already tracked per service. At 0, 2, 16 and 64 services,
time was 20.57–20.87, 27.13–27.50, 77.09–77.42 and 239.79–242.71 ms before,
21.09–21.11, 20.91–21.03, 20.93–21.06 and 21.01–21.07 ms after. Template,
callback and effect scopes now restore the original map and merge just their
own reads, including partial reads on failure. Scripting suite passed 467
tests serially. Both timings are isolated measurements, not frame speedups.

## 2026-12-12 — Layer prewarm, allocation and first presentation

Release, LTO off, 16 codegen units, gpu and allocation-profiling, three fresh
processes per mode. `software_layer_prewarm_profile` (testing backend, Glass
wallpaper picker, six entries, 15 preparations per process, 1920×1080 fallback)
had median Rust allocations of 10,544,824–10,552,808 bytes before and
2,196,473–2,199,529 after. Median elapsed time went from 7.68–8.06 to
4.03–4.27 ms. A detached scene recorder skips allocating the never-presented
software output and the GPU worker registration. The second build also
includes the scoped-read optimization above.

`live_layer_first_open` on Wayland GPU, fixed service data, seven hidden Glass
layers, sampled four seconds into boot. Settings is now a promotable layer
and was prepared despite the earlier window exclusion. All layers prepared
used 217.36–220.38 MiB heap and 434.60–442.45 MiB RSS. No preparation used
160.46–164.66 MiB heap and 346.04–355.15 MiB RSS, but dashboard first commit
took 71.98–88.92 ms vs 22.99–42.46 ms and radial launcher 57.15–75.23 vs
33.01–57.67 ms. Preparing only never-painted, non-promotable layers used
176.26–207.11 MiB heap and 346.04–412.52 MiB RSS, dashboard 29.48–37.65 ms
and radial launcher 37.07–42.43 ms. Accepted tradeoff: first Settings commit
50.02–78.02 ms vs 26.18–55.69 ms. Build work ran concurrently. These are
startup samples, not steady-state desktop memory or display latency.

## 2026-12-12 — Glass dock hover invalidation

Release, LTO off, 16 codegen units, GPU and allocation profiling in the combined build. The CPU `glass_dock_hover_animation_profile` used 10 pinned apps, 150 installed, 2880×180, 60 frames at 16 ms, second sweep in each of three fresh processes. Hover and neighbor classes now read the hovered index directly. Patches that preserve trigger identity and popup policy skip disclosure traversal. Sorted dirty paths share their ancestor walk and closed popup candidates stop tracking outer geometry until reopened.

In the first series, baseline mean 2.462–2.666 ms and p90 4.561–5.187 ms, direct class bindings alone 2.010–2.304 and 3.349–3.995 ms, then shared paths and scoped disclosure 2.038–2.417 and 3.240–4.351 ms. Child request visits fell from 1,522 to 847 and disclosure visits from 1,590 to zero. Later unpinned runs including the closed popup shortcut spanned 2.320–4.401 ms mean and 3.967–7.521 ms p90 as power and load changed.

Repeated on battery with taskset CPU 6, alternating original and final binaries and corresponding dock sources via read-only mounts, three processes per side. Child visits 1,440–1,460 → 769–793 and disclosure 1,590 → 0. Mean 3.661–4.360 → 3.386–4.690 ms, p90 6.484–8.069 → 5.967–7.618 ms. This establishes reduced traversal. Wall time ranges overlap.

The `live_glass_replay` CPU fixture now mounts the same launcher and samples both 16 ms and 120 Hz after warmup. The input route remains 20 tiles × 100 ms, six positions per tile. Either cadence alone missed a frame class maximum on the GPU, with one outlier in 237–240 frames. The check still compares every pass against the same class and permits zero outliers.

With both sampling cadences, the first GPU run stopped before reporting the gate when Settings lacked an Appearance navigation item. The next two fresh Wayland processes on battery completed the full replay with zero outliers in 126 and 151 live dock frames. Those runs do not establish throughput at 120 Hz.

## 2026-12-12 — Theme snapshot sharing and Settings first paint

Release with LTO off, 16 codegen units, GPU-enabled shell and allocation counters enabled on the frontend runtime itself. All comparisons below alternate three fresh processes per build pinned to CPU 6 on battery. Times vary with power management. Settings uses the Liquid Glass catalog with the Settings module added, 1100×900 CPU raster, 164 nodes and no injected live service payloads. `settings_first_paint_profile` mounts 12 fresh surfaces per process after compiling the catalog. Report the first paint separately from the median of the next 11. Allocation totals are cumulative Rust thread allocation bytes, excluding mount, and cannot be read as RSS.

Heaptrack on the baseline attributed 92,388 allocations across 12 paints to capturing the active theme. Snapshots now share token, default, rule, module, part and provenance collections until mutation. The embedded fallback is parsed once. `default_theme()` after one warm-up, 128 black-boxed lookups and drops of the 253-token recovery theme in a release-linked Rust probe, with collection sharing in both builds: reparsing 35,466–37,180 µs, cached 36–49 µs. This excludes initial parsing. All 61 enabled theme tests passed, including snapshot isolation, editing, and serialization.

`settings_first_paint_profile`, original → shared collections and fallback: first paint 54.802–58.689 → 52.133–59.893 ms and 13.819–13.869 → 13.281–13.315 MB. Subsequent fresh surface medians 20.586–25.198 → 18.419–19.238 ms and 8.884–8.939 → 8.366–8.429 MB. The cold process timing is inconclusive.

## 2026-12-12 — Prepare matched style rules on demand

Same release profile, CPU 6, three alternating processes per side, shared themes in both. The rule index covers unopened pages too. It now lowers declarations on the first match and formats a selector only when diagnostics are requested. The 367 enabled element tests passed, including concurrent use of one index with different variable overrides.

`settings_first_paint_profile` as above: first paint 43.075–44.003 → 42.116–45.547 ms and 13.281–13.282 → 13.077 MB. Subsequent fresh surface medians 13.122–14.001 → 13.140–13.737 ms and 8.351–8.379 → 8.163–8.176 MB. `settings_page_switch_profile` 1100×900, default theme with audio/network catalog, sum of 17 handler-plus-paint times: first tour 307.5–373.2 → 290.2–302.3 ms, second tour 224.0–348.0 → 221.5–239.0 ms. No callback budget errors were reported. Allocation savings were more consistent than timing.

## 2026-12-12 — Full frame snapshot construction

Frame capture now builds the final identity and node indexes during the preorder walk. Child and semantic references reuse those identities. Parents accumulate text directly from their children in order, skipping empty labels. This removes a scan over descendants per ancestor, reference maps used just for validation and projection, and repeated allocations for runtime tags and placeholder accessibility values.

Release, LTO off, 16 codegen units, standalone Rust probe linked against the same elements crate, CPU 6 on battery. Three alternating processes per side, one warm-up then 60 complete `FrameSnapshot::capture` calls and drops without a previous snapshot. Each fixture has one column and 512 keyed descendants. Each branch ends in a text node named cell-N inside the stated number of boxes. A counting system allocator recorded allocation calls and requested bytes per capture.

- 128 branches × 3 boxes: 118.394–120.864 → 105.826–109.584 ms per 60, 21,329 → 16,841 allocations, 3,823,880 → 3,487,849 bytes.
- 8 branches × 63 boxes: 120.979–125.262 → 110.676–116.649 ms per 60, 22,152 → 17,543 allocations, 4,048,918 → 3,706,743 bytes.
- `settings_first_paint_profile`, same 164-node fixture and alternating runs as above with lazy style rules on both sides: 13.077 → 12.963–12.964 MB for the first paint, 8.147–8.175 → 8.050–8.113 MB medians for the next 11. Timing ranges overlapped (41.974–61.955 → 43.550–49.501 ms cold and 13.071–20.500 → 13.600–16.109 ms subsequent medians).

All 368 enabled element tests passed, including frame validation, dirty/full equivalence and nested label order.

## 2026-12-12 — Combined Settings and layer check

Before the snapshot sharing, recovery theme, matched rules and frame construction changes above versus all four together. Release, LTO off, 16 codegen units, shell GPU and both allocation features, CPU 6 on battery. Three alternating processes per build. The 164-node 1100×900 CPU `settings_first_paint_profile` first paint used 13.818–13.819 → 12.932–12.963 MB and 57.868–60.874 → 55.081–59.426 ms. Medians of the next 11 fresh surfaces used 8.883–8.970 → 8.066–8.111 MB and 21.491–23.619 → 18.523–22.161 ms. For `software_layer_prewarm_profile` (15 fresh hidden Glass wallpaper surfaces per process) median allocation was 2.197–2.205 → 2.116–2.116 MB, median 4.150–12.449 → 4.553–5.333 ms and p90 8.170–15.224 → 7.518–9.928 ms. The timing ranges overlap, and these thread allocation counters do not measure retained memory or GPU resources.

## 2026-12-12 — QuickJS preparation and synchronous actions

A bounded process cache shares only source-derived JS, erased TS and Luau bridge source. The key compares language and full source. At most 32 entries of at most 32 KiB of counted text each are retained. The Luau bridge releases its initializer after mounting. Permissions, globals, models, handlers and execution budgets remain per instance. The prelude now looks up the current model and dispatch binding without evaluating source strings on each action. String, boolean and null inputs bypass JSON reparsing. An empty request queue avoids a splice and JSON round trip while retaining the two-byte output charge.

`javascript_component_profile`, release LTO off, 16 codegen units, CPU 6 on battery, three alternating fresh processes per build. One warm-up mount for each Phosphor script, then 48 mounts and drops and 2,000 synchronous handler calls on the original instance with alternating text and emoji, no template expressions or rasterization. Baseline → combined change:

- TypeScript URL tool: 33.291–77.373 → 28.583–31.360 ms for mounts, 33.854–54.304 → 24.502–25.916 ms for actions.
- JavaScript codepoint reader: 33.985–44.282 → 31.065–34.099 ms for mounts, 43.092–43.979 → 32.030–35.164 ms for actions.

One baseline run was particularly slow. The JS mount ranges overlap. The profile covers repeated mounts and synchronous publication only, excluding first process initialization.

### 2026-12-12 — Keep fixed-weight glyph hinting independent of variable fonts

The live replay now names paint commands in first-frame traces. A sampled Settings opening spent 18.2 ms on text in 20.8 ms of paint. A separate instrumented capture recorded 304 atlas misses across Google Sans Flex, DejaVu Sans Bold and FreeSans Bold at 11–26 px. Swash 0.2.7 retains variation coordinates when the next font has no weight axis. That makes static hint instances repeatedly fail the coordinate comparison. Two lazy scaler contexts selected by presence of the weight axis keep the bounded Skia atlas as the sole glyph image cache. Both reset on font database replacement.

Isolated release probe (rustc opt-level 3, release dependencies with LTO off and 16 codegen units, CPU 6 on battery). Replay the 304 captured keys in order, fonts already loaded, fresh contexts for each of 15 passes per configuration. Single context 8.175–9.578 ms (median 8.459) → split by weight axis 2.342–3.349 ms (median 2.369). Compared all placements, content types and image bytes exactly on the first pass. An earlier diagnostic split by size above 14 px failed to help (15 passes, 22.227–24.937 → 21.879–25.444 ms). Clock speeds varied across runs. These are isolated raster timings, excluding layout, scripting and GPU submission.

Release validation (GPU, allocation profiling, LTO off, 16 units): 491 renderer tests passed, 55 ignored. live_glass_replay passed with 154 dock frames and zero visit outliers. Single Settings observation: 11.3 ms text, 15.4 ms paint, 108.8 ms total including 49.4 ms tree build. The sampled earlier total was about 96 ms. Different instrumentation and load preclude a whole-frame speedup claim.

### 2026-12-12 — Prepare large imported Luau bytecode during idle time

A hidden promotable layer skips painting and queues at most one worker compilation for its largest local Luau script between 32 and 256 KiB. No script runs and no UI tree is retained. The immutable module snapshot supplies the same ordered template expressions as a mount. The shared bytecode cache matches the whole combined source and normal mount still handles misses and reports errors. Settings is the only shipped module with a qualifying script (PrefsPage). Preparation moves compilation earlier and can retain source and bytecode even for a window never opened.

Release with LTO off, 16 codegen units, allocation profiling, CPU 6 on battery. Four pairs of fresh processes, alternating order, settings_first_paint_profile, 1100×900 CPU raster, loaded Glass catalog, first of 12 mounts, 164 nodes. Default → MESH_PROFILE_PREPARE_IMPORT=1 (synchronous preparation timed separately at 3.937–4.679 ms):

- PrefsPage mount 9.313–11.264 → 4.754–7.156 ms. Tree build 13.633–18.259 → 7.797–11.389 ms.
- First paint 49.280–61.584 → 44.117–57.544 ms. Ranges overlap. Painting-thread cumulative allocations 12,962,880–12,963,264 → 12,720,823–12,721,719 bytes. This excludes preparation and does not establish a reduction in resident memory.

Validation: 472 scripting tests, 28 selected shell tests and 26 Settings tests passed. A live GPU replay passed with 150 dock frames and no visit outliers. Its first Settings frame measured 88.8 ms, including 19.2 ms in PrefsPage. The intermittent zero-sized navigation tab did not reproduce in this run.

### 2026-12-12 — Share host font metadata across registry snapshots

The system catalog, registry host database, and a mapping-only registry now share one immutable database. Loading the first bundled face detaches the candidate with Arc::make_mut. Registry clones can still share this effective database. The text engine dropped an unused database clone alongside the owned Cosmic Text FontSystem. The renderer still gets a private database so it can manage its own font resources and invalidate glyphs on replacement.

Standalone release probe linked against the workspace resources and render libraries (rustc opt-level 3, release LTO off, 16 codegen units, CPU 6 on battery). Three alternating pairs of fresh processes, six iterations each, using discover_system_resources on 903 faces in 286 families. Count requested live Rust heap bytes with a System allocator wrapper, taking deltas after each operation with prior objects kept alive. Min and max were identical across 18 samples per version:

- FontRegistry::from_catalog followed by replace with no packs or overrides, 657,466 → 13,262 bytes.
- Clone of that registry, 657,466 → 13,262 bytes.
- TextRenderer::set_font_database from the registry on a fresh renderer, 646,082 → 323,980 bytes.

Combined saving with one registry snapshot was 1,610,510 bytes. This excludes the original catalog, native allocations and allocator overhead. The probe does not establish a process RSS reduction or quantify profiles loading bundled faces.

Release validation passed 42 resource, 491 renderer and 471 shell tests, including mapping-only sharing, bundled family checks and glyph invalidation on database replacement. The three suites skipped 83 ignored tests.

### 2026-12-12 — Glass memory churn and retired theme revisions

Release GPU with allocation profiling, LTO off, 16 codegen units. A live_memory_churn check on battery after font sharing, fixed service data and no real providers, requested Settings, dashboard and radial launcher together for 700 ms then hid them for 500 ms over 20 cycles. One process, cycle 0/4/9/14/19/20 anonymous MiB 194.4/226.1/226.8/226.8/227.1/227.2. RSS 337.5/370.2/370.9/370.9/371.2/371.3 MiB. Most growth occurred by cycle four. The harness queues show/hide requests without checking that every surface presented.

A symbolized heaptrack capture of live_profile_switch_memory (Glass ↔ desk, three round trips with four seconds between changes) compared outstanding requested bytes by allocation stack at 21 and 30 seconds. StyleValue hash table growth accounted for about 1.52 MB of the roughly 3.2 MB difference. A dominant path was apply_theme_component_defaults under restyle_subtree_with_index. These samples include transient work and the profiler changes timing. This does not attribute all process growth to styles.

The thread-local defaults cache used to keep up to 16 revisions even after all owning themes were dropped. On insertion of a new revision it now discards defaults whose weak revision handle has expired. Live clones keep their shared entries and the LRU limit still applies to live themes.

Standalone release probe linked to the elements and theme libraries, opt-level 3, CPU 6, three alternating fresh processes per build, System allocator wrapper tracking net Rust heap bytes. Create and drop 20 sequential themes with 10 modules each, 64 string tokens per module, resolving row, column, text, box, icon, button, switch and input per module and asserting 64 custom properties per result. Each version had identical min and max across runs. After dropping revision 1: 804,930 → 805,042 bytes, revision 5: 4,020,626 → 809,558, revision 16: 12,860,360 → 818,766, revision 20: 12,866,056 → 821,614. The prior curve flattened near its revision limit. These counts exclude native heap and allocator overhead.

Live verification: live_profile_switch_memory, same GPU release build settings, two fresh processes per build, five Glass ↔ desk round trips at four-second intervals, suppressed backends and two glibc arenas. After round trip five, mallinfo2 uordblks was 261.0–262.3 → 241.3–246.2 MiB, RSS 434.2–449.6 → 416.5–422.4 MiB. From round trip one to five, uordblks grew 60.5–60.6 → 43.4–44.0 MiB. From trip three to five alone, growth was 10.1–10.2 → 1.3–1.5 MiB. Baseline processes overlapped compilation, the first revised run overlapped unit tests and the second ran independently. The final replay's sandbox active-profile file was observed alternating through all ten switches. Heap and resident totals include other work and do not isolate this cache. Theme (61), elements (369) and shell (471) release tests passed.

### 2026-12-12 — Share identical prepared icon fonts on resource replacement

Symbolized allocation stacks showed two simultaneous 15,073,288-byte Arc allocations in prepare_icon_pack_bindings_with_catalog for the 15,073,268-byte Material Symbols file. Both Glass and desk use it. The preparation worker now borrows a handle to the active registry, obtains a candidate by pack ID and alias under the lock, and compares the entire newly read, validated file outside the lock. Only equal contents reuse the allocation. Path, fingerprint and glyph-map preparation still run for each candidate. There is no global font pool. Temporary file reads still allocate.

Release GPU, allocation profiling, 16 codegen units, LTO off. Four heaptrack processes running live_profile_switch_memory with two requested Glass ↔ desk round trips each, alternating before and after. Counted outstanding 15,073,288-byte allocations using heaptrack allocation IDs and their matching frees. Peak simultaneous copies 2–3 → 1–1. Total allocations of that size 3–4 → 1–1. Instrumentation affected timing and the original driver could queue a new switch before the last finished, so these captures are evidence of overlapping copies only. The replacement regression checks pointer sharing on identical bytes, reloading valid altered bytes and rejecting corruption at the same path.

The revised live_profile_switch_memory waits for the expected active profile, no pending switch and no remaining handoff before sampling or issuing the next request. The five-round-trip release GPU run verified ten switches. Skia shared resource cache readings were 0.00 MiB at startup and after every round trip. The final mallinfo2 sample was 244.8 MiB allocated and 128.4 MiB free in arenas. In a separate heaptrack replay with two verified round trips, one Material Symbols Arc allocation served all five profile states. Two outstanding 20,736,000-byte raster allocations overlapped before teardown. The mapping between these buffers and earlier growth still needs investigation.

### 2026-12-12 — Stream module source and lock digests

A startup heaptrack stack from module_tree_digest_excluding read the entire 15,073,268-byte Material Symbols file into a Vec. The lock and source paths now reuse one scratch buffer per tree, capped at 64 KiB. File sizes frame the same SHA-256 input. Truncation or growth relative to the scanned length returns an error before publishing a memo entry.

Release module library, LTO off, 16 codegen units, standalone rustc opt-level 3 probe pinned to CPU 6 on AC, seven alternating pairs of fresh processes calling module_tree_digest on modules/icon-packs/material-symbols once with a warm filesystem. Peak requested Rust heap above entry using a counting System allocator was 15,074,430–15,074,430 → 67,174–67,174 bytes. Elapsed 31.500–43.078 ms (median 35.127) → 18.899–25.196 ms (median 21.887). All 14 hashes matched sha256:7948523421b846608c6c1069064763202fac62e9504d5af5d0f9f3a7988fef46. Only one tree digest is measured here, excluding the rest of startup.

### 2026-12-12 — Retire GPU image references across resource revisions

ImageResidency held old profile images until its 96 MiB LRU filled. It now releases the working set on the first frame from a newer resource revision. Late snapshots can still draw from their immutable pictures but cannot evict or populate the new revision. Unchanged resources can need readmission after a resource change. Steady frames keep the existing policy.

Symbolized heaptrack, GPU release with allocation profiling, 16 codegen units, LTO off, two verified Glass ↔ desk round trips per process. One capture each. Before, two 20,736,000-byte output rasters allocated at 6.32 and 48.86 seconds survived together to teardown at 73.63 seconds. After, the first two raster lifetimes were 6.87–21.53 and 34.23–51.11 seconds, with a third allocated at 59.90 seconds. No overlap. Separate non-instrumented revised replays showed 19.78 MiB of current prepared wallpaper and zero decoded source bytes at all twelve Glass samples. Active wallpaper bytes exclude old pictures and GPU textures.

492 renderer tests passed, including out-of-order image admission. The first required-GPU test invocation outside the development shell failed device discovery. With MESH_REQUIRE_GPU=1 inside nix develop, gpu_workload_visual_match_gate and gpu_workload_frame_cost_gate passed on the RTX 4060 Laptop GPU and Radeon 780M. Six workloads on 1840×1800 targets, four warm-up frames and three groups of 20 measured frames, no warm bitmap transfers. The full 60-card Settings workload averaged 2.230–2.389 ms/frame on NVIDIA and 3.631–4.156 on AMD against 16.67 ms. These are check results for the revised build only.

Live comparison on AC, live_profile_switch_memory, same GPU release configuration, two arenas, fixed service input with providers suppressed, five Glass ↔ desk round trips with each transition checked and at least four seconds between requests. Two fresh processes per build from matching source except for the GPU retirement and wallpaper instrumentation. Round trip five mallinfo2 uordblks 241.4–248.8 → 179.8–186.1 MiB, free arena space 56.6–85.3 → 40.9–55.1 MiB, RSS 414.8–519.7 → 359.1–360.2 MiB. One baseline overlapped compilation and included a 35.2 MiB mmap at the last sample. The separate baseline after both revised runs had no compilation and ended at 414.8 MiB RSS. From trip one to five uordblks grew 43.2–45.0 → 3.2–3.8 MiB. A separate earlier baseline before digest streaming ended at 244.8 MiB allocated and 455.7 MiB RSS. The remaining warm-up cost and free arena space are distinct from the obsolete image references.

The final shell release suite passed 472 tests, with 27 ignored. The renderer suite had 55 ignored tests, including the two GPU gates run separately.

### 2026-12-12 — Settings snapshots share their validated schema registry

In a release heaptrack trace of Glass → desk → Glass, the settings store clone in profile commit accounted for 4,080,909 additional live bytes between 9.2 and 36.7 seconds. Snapshots now share an immutable registry and replace it transactionally. The clone test checks pointer identity and independence after replacement. Release, 16 codegen units, LTO off, GPU + allocation profiling, two live_profile_switch_memory runs per version, five round trips each with backends suppressed and all handoffs verified. After one round trip malloc in use was 176.6–182.3 → 178.3–179.5 MiB, after five 179.8–186.1 → 182.2–182.9 MiB. RSS after five was 359.1–360.2 → 348.1–348.8 MiB. Heap ranges overlap, so the avoided clone does not establish a whole-process heap improvement. 67 config and 472 shell tests passed.

### 2026-12-12 — Keep the last theme change as a prepared document

The Glass → desk → Glass heaptrack trace showed a net 4,947,852 bytes attributed to theme publication between 9.2 s and 36.7 s. Other large stacks included graph construction (5,895,196 bytes) and schema registration (4,034,993 bytes). These are allocation sites in one instrumented run, not leak estimates. The latest change now uses the shared UTF-8 document as its sole retained representation. This replaces the change cache and source tree. Snapshot revalidation remains unchanged. Rollback shares the original document. The large-token regression reads the entire change through revisioned pages, verifies the 100,000-byte value and checks removal and stale revisions. All 472 non-ignored shell tests passed.

Release GPU + allocation profiling, 16 codegen units, LTO off, live_profile_switch_memory, two fresh processes per build, five verified Glass ↔ desk round trips each with backends suppressed and schema sharing in both builds. Malloc in use after one round trip 178.3–179.5 → 174.1–175.8 MiB and after five 182.2–182.9 → 177.6–178.9 MiB. RSS after five increased from 348.1–348.8 to 360.2–399.3 MiB. Arena free space after five was 69.9–73.6 → 66.0–99.9 MiB. All post-switch samples held 19.78 MiB of prepared wallpaper. One new startup sample had no prepared wallpaper, so startup-relative deltas are not comparable. Retain for lower live heap and shared rollback, investigate residency separately.

### 2026-12-12 — Share installed graph inventory across activation and rollback

An installed graph now shares immutable inventory and uses copy-on-write discovery diagnostics. Revision changes stay local to the handle. The new isolation test confirms a failed discovery can change the candidate revision and diagnostics while the active module retains the same address. 386 module and 472 shell tests passed.

Isolated release measurement, 16 codegen units, LTO off. A scratch rustc -O harness linked the release module library, loaded config/module.json with the Glass profile (180 modules), then cloned and dropped a black-boxed graph 100 times per sample, five samples per build. A counting System allocator recorded requested bytes after loading. 97.59–174.21 ms and 270,202,900 bytes per 100 copies → 2.374–3.562 µs and zero allocated bytes. This excludes graph construction, resolution and file I/O.

GPU release plus allocation profiling, same compiler settings, live_profile_switch_memory, two runs per build of five verified Glass → desk → Glass round trips on AC with suppressed providers. Final malloc in use 177.6–178.9 → 168.2–171.4 MiB. Final RSS 360.2–399.3 → 337.8–406.6 MiB. One new process held an additional 35.2 MiB mmapped source image and the other had already released it. The prepared copy was 19.78 MiB throughout the post-switch comparisons. No consistent RSS reduction established.

### 2026-12-12 — Opaque RGB wallpaper conversion and idle release

Release, LTO off, 16 codegen units, renderer GPU build, rgb_wallpaper_conversion_cost, six alternating samples per path converting 3840 × 2400 RGB8 to an opaque RGBA8888 Skia image including input release. Intermediate RGBA and SkData copy 90.90–101.29 ms → direct writes to immutable bitmap storage 21.91–30.04 ms. Removes the 36,864,000-byte intermediate raster. File decode and GPU upload excluded. Exact 37 × 13 PNG and JPEG readback matched. 493 renderer tests and the required GPU visual and frame cost checks passed.

Changing wallpaper paths now schedules delayed idle reclaim even without visibility changes or prewarm. Unrelated commits keep the existing deadline. 473 shell tests passed. Release GPU plus allocation profiling, same compiler settings, live_profile_switch_memory, two runs per version with five checked Glass → desk → Glass round trips each and providers suppressed. Before and after adding scheduling to the direct conversion build, final malloc in use 170.8–172.4 → 168.0–168.1 MiB and RSS 360.9–422.3 → 333.9–359.6 MiB. One after run crossed a short suspend. Both after runs ended with zero source and 19.78 MiB prepared. Three of ten intermediate or final samples still held 35.16 MiB decoded. Idle timing varies, so these samples do not establish an RSS improvement.

### 2026-12-12 — Serialize borrowed service state for the QuickJS bridge

The proxy now serializes filtered fields directly from the shared service payload or absent defaults, without a mutable state clone, temporary tracking vector or second tree for the envelope. Event handlers capture the event list independently of the initial state. The proxy still records each visible contract field and applies feature gating to default and replacement values. The new feature test covers providers with and without fan control.

Release, LTO off, 16 codegen units, javascript_service_snapshot_profile. Five samples per configuration, 200 audio state applications and reactive turns per sample with alternating volume and a device list consumed by a mounted TypeScript component. One device 5.41–6.62 → 5.21–6.14 ms, overlapping. With 128 devices 70.50–72.82 → 55.52–56.51 ms. Excludes mount, input construction, rendering and presentation. All 473 non-ignored scripting tests passed.

### 2026-12-12 — Release retired template rows and bound list scratch storage

The template locals cache keeps weak identities and direct Lua table handles, sweeps dead entries after insertions proportional to the live set (minimum 64) and resets on uninitialization. A weak identity reserves the allocation address without keeping a row or outer binding alive. The cap remains 4096. Reuse, nested access and teardown are tested.

Release, LTO off, 16 codegen units, template_locals_churn_profile, first sample in each of five fresh processes. 200 windows of 20 six-field application rows and five lookups per row, retaining weak probes, two full collections before reading final Lua usage. Rust rows still owned 4000 → 0, additional Lua heap 3,333,536–3,497,136 → 84,920–117,640 bytes. Build and lookup time excluding final collections 28.32–56.40 → 20.33–21.12 ms. Reusing the same VM between baseline samples confounded heap deltas with deferred registry cleanup, so use fresh processes. Integrated launcher_typing_profile with allocation profiling, 300 apps, six rounds of "n 2", last round, four alternating processes per build. Narrowing from 300 to 111 results with 20 visible cells took 11.71–20.45 → 10.32–16.07 ms. Overlapping ranges preclude a typing speed claim.

List construction now borrows slices, reserves key storage only for patchable loops, moves keys into shared metadata and borrows them when serializing identities. Same release launcher workload, four alternating processes per build. Narrowing keystroke allocations 37,979–37,981 → 37,962–37,965, requested bytes 4,294,127–4,326,847 → 4,289,271–4,338,351 and latency 14.23–20.70 → 14.79–16.35 ms. The allocation count dropped slightly. Total bytes and latency overlap. 109 compiler, 826 frontend runtime and 474 shell tests passed on this build.

### 2026-12-12 — Share cached loop results with the renderer

A heaptrack run of 12 launcher typing rounds attributed 174,500 of 950,969 allocation events between 2.0 and 3.5 seconds to compiled expression evaluation as the first MESH caller outside the allocator. The compiler now requests an immutable array handle for iteration. Runtime evaluation retains normal Luau execution and dependency tracking, while the expression cache and renderer share the same returned array. Preview resolvers default to their regular evaluator. A test checks shared identity on an unrelated write and preservation of the old array on replacement.

Release, LTO off, 16 codegen units, allocation profiling, launcher_typing_profile, four alternating fresh processes per build. Six rounds of "n 2" on a 1920 × 180 CPU buffer with 300 apps. For the final narrowing keystroke (111 matches, 20 cells), allocations dropped from 37,962 to 36,792 and requested bytes from 4,289,271 to 4,204,554 in all four comparisons. Elapsed time 10.14–19.44 → 15.16–17.40 ms. Power changed during this session. No reliable latency improvement established.

The integrated release build passed 475 scripting, 826 frontend runtime, 474 shell and 109 frontend compiler tests. One live_glass_replay on battery with the GPU raster path and fixed service inputs passed during runtime verification. Settings opened in 68.90 ms from the show request and scrolling produced 147 Settings frames, render p90 3.57 ms. All 174 sampled dock frames stayed within the visit envelope. This single verification run did not reproduce the earlier missing Appearance target.

### 2026-12-12 — Share CSS transition source lists on style copies

The October 18 experiment with a shared resolved transition vector showed no measurable restyle improvement. The resolved vector stays unchanged. Instead, the four independently cascaded longhand lists now share one copy-on-write allocation when authored. Unstyled nodes reserve no space for list headers beyond the optional pointer. The clone test expands a truncated property list and checks subsequent overrides cannot change the original durations.

Release, LTO off, 16 codegen units, allocation profiling, battery power, four paired processes with order reversed on alternating pairs. launcher_typing_profile, six rounds of "n 2" on a 1920 × 180 CPU buffer, last keystroke narrowing 300 to 111 results with 20 visible cells. Allocations 36,792–36,799 → 34,592, requested bytes 4,204,554–4,319,074 → 3,824,321 and elapsed time 10.01–24.35 → 12.13–18.73 ms. settings_first_paint_profile, 164 nodes, 1100 × 900 CPU buffer, 12 mounts per process. Initial requested bytes 12,950,667–12,985,419 → 12,388,606–12,419,806. Median requested bytes for mounts 1–11 were 8,054,280–8,154,392 → 7,553,483–7,704,403 and median times 13.83–20.61 → 14.63–18.25 ms. Timing ranges overlap. The release suites passed 370 element, 55 animation, 493 renderer, 109 compiler, 826 frontend runtime and 474 shell tests.

### 2026-12-12 — Reuse synced Luau arrays during template evaluation

A successful compound global sync keeps a weak reference to its state snapshot. The template still executes the Luau expression and checks its reads and nested table fingerprint before sharing an array. A scripting regression test mutates a nested row between syncs and checks both the updated result and the original snapshot.

Release, LTO off, 16 codegen units, allocation profiling on battery, four alternating pairs of fresh processes. launcher_typing_profile, CPU 1920×180, six rounds of “n 2”, 300 apps narrowing to 111 with 20 visible cells. The final keystroke went from 34,592–34,592 to 30,588–30,588 allocations and 3,824,321–3,824,321 to 3,617,756–3,617,756 requested bytes. Elapsed ranges 9.65–17.26 vs 9.03–17.31 ms overlap. settings_first_paint_profile, CPU 1100×900, 164 nodes, first of 12 mounts, requested 12,419,550–12,420,318 vs 12,397,413–12,397,797 bytes. No latency claim. Release suites passed for scripting (476), frontend (109), frontend runtime (826) and shell (474).

### 2026-12-12 — Borrow Luau keys in the environment lookup callback

The environment lookup callback ignores its implicit receiver using mlua's stack truthiness conversion and passes the Lua string back into the scalar and fallback tables. Only a new effect dependency needs a Rust string copy. Release, LTO off, 16 codegen units, allocation profiling, battery, four alternating fresh process pairs. launcher_typing_profile, six rounds of “n 2”, 300 apps narrowing to 111 with 20 visible cells, CPU 1920×180. Final keystroke 30,588–30,590 → 29,336–29,336 allocations, 3,617,756–3,650,476 → 3,598,845–3,598,845 bytes requested, 9.73–18.13 → 10.60–14.17 ms. settings_first_paint_profile, first of 12 mounts at 1100×900 CPU, 164 nodes, requested 12,397,413–12,397,541 → 12,373,180–12,373,308 bytes. Timing inconclusive. The historically intermittent thread_vm_reclaims_dropped_context_environments failed once (81,800 bytes above settled). It passed 10 isolated runs per binary and the full scripting rerun (476). No threshold change.

### 2026-12-12 — Convert flat Luau records during state sync

Arrays of plain scalar records use direct mlua sequence and field iteration. Other shapes fall back to the original serde conversion, including nested rows, holes, metatables, unsupported keys and invalid UTF-8. scalar_record_conversion_matches_luau_serde exercises both paths. Release, LTO off, 16 codegen units, allocation profiling on battery, four alternating fresh process pairs. launcher_typing_profile, CPU 1920×180, six rounds of “n 2”, 300 apps narrowing to 111 with 20 visible cells. Last keystroke 29,336–29,337 → 27,886–27,886 allocations, 3,598,845–3,615,205 → 3,513,417–3,513,417 requested bytes, 9.17–18.49 → 8.01–13.48 ms. settings_first_paint_profile, first of 12 mounts at 1100×900 CPU, 164 nodes, requested slightly more (12,373,180–12,373,564 → 12,373,940–12,374,324 bytes). Timings overlap.

### 2026-12-12 — Combined runtime verification

Before the three Luau changes above vs all three together, release with allocation profiling, 16 codegen units, LTO off, battery, four alternating fresh process pairs. launcher_typing_profile, CPU 1920×180, 12 rounds of “n 2”, 300 apps narrowing to 111 with 20 visible cells. Last round's narrowing keystroke 34,592–34,596 → 27,886–27,887 allocations and 3,824,321–3,889,761 → 3,513,417–3,529,777 requested bytes. Per-process medians over rounds 2–12 for that keystroke, input 1.2–1.6 → 0.9–1.2 ms and total 14.7–18.7 → 12.7–16.1 ms. Total time ranges overlap. These are allocation requests during input and paint, not resident memory. Release suites passed for scripting (477), frontend (109), frontend runtime (826) and shell (474). The shared transition style build also passed gpu_workload_visual_match_gate and gpu_workload_frame_cost_gate on Radeon 780M.

### 2026-12-12 — Let Skia select wallpaper mip levels on demand

Explicitly disabling mip sampling for enlarged images failed exact pixel comparison at 179×81, blur 1.5. Rejected. Keeping linear mip sampling while dropping the explicit with_default_mipmaps call matched every byte of the eager reference on native, enlarged, cropped and reduced fixtures. All 494 renderer tests and both GPU workload gates passed.

blurred_wallpaper_preparation_cost, release renderer-gpu, LTO off, 16 codegen units on battery. Four alternating fresh process pairs. Each clears prepared images for four rounds per size and prepares 1.0 and 1.5 px blurs of a 2880×1800 source using CPU Skia. Per-process median milliseconds for both blurs at native size 437.9–461.5 → 370.8–405.3, 3200×2000 732.3–771.9 → 650.9–694.2, 1920×1200 274.3–315.4 → 261.3–287.0 (overlap). Peak process RSS 183,024–183,256 → 156,188–156,416 KiB. One heaptrack run each showed 24 → 0 source copies of 20,736,040 bytes and peak live allocations 176,770,872 → 149,122,484 bytes. Prepared blur cache size itself is unchanged.

### 2026-12-12 — Share direct RGB raster conversion with image assets

The raster file loader and wallpaper now use the same immutable Skia bitmap conversion for RGB8. Asset images keep the existing Unpremul metadata and wallpapers keep Opaque. The existing dimension gate and non-RGB8 path are unchanged. raster_asset_preserves_rgb_and_translucent_channels compares odd-width JPEG, RGB PNG and translucent PNG against the image decoder byte by byte.

rgb_asset_decode_cost, release renderer-gpu, LTO off, 16 codegen units on battery, four alternating fresh process pairs. Each writes one 3840×2160 JPEG to tmpfs, then measures six uncached file decodes through Skia image creation. Median per process 133.239–179.495 → 64.873–87.636 ms. Whole test peak RSS including fixture creation 150,084–150,576 → 125,532–125,972 KiB. 495 renderer tests passed, plus gpu_workload_visual_match_gate and gpu_workload_frame_cost_gate on Radeon 780M.

### 2026-12-12 — Share one immutable raster across icon workers and paint

raster_variant_paint_cost, release renderer-gpu, LTO off, 16 codegen units, AC power, eight alternating pairs of fresh processes. 48 192×192 raster variants (half tinted, half multicolor), CPU raster paint then ten warm passes. Rejected the first shared-image version that converted channels in place after resize and copied into SkData. Construction alone rose from 11.13–12.58 to 13.92–15.02 ms.

The retained path fills a single immutable Skia bitmap, shares it directly across threads and skips the resize copy at source size. The extra thread-local image cache and Arc pixel copy are gone. Repeated against the original baseline, build 11.25–12.30 → 4.14–5.57 ms, build plus first paint 20.08–22.91 → 9.39–11.44 ms, mean warm pass 5.00–5.21 → 5.00–5.34 ms (overlap). Peak test RSS 25,348–25,844 → 17,772–18,248 KiB. 496 renderer tests passed, including crossing threads with both alpha types and tinting. gpu_workload_visual_match_gate and gpu_workload_frame_cost_gate passed.

### 2026-12-12 — Bound the last-painted file raster cache

A fallback stretched during a pending resize could keep up to 1,024 previous rasters alive after the main cache had evicted them. Use the main cache's 48 MiB pixel budget independently in the fallback LRU, keep the 1,024 entry ceiling, skip retaining the link list and refresh recency even for repeated image IDs. A regression test checks recency and replacement at a new size.

painted_raster_churn_cost, release renderer-gpu, LTO off, 16 codegen units on AC, eight alternating pairs of fresh processes. Create and remember 24 distinct 1024×1024 images and check each immediately. Retained fallback pixels 96–96 → 48–48 MiB. Peak test RSS 112,156–112,672 → 67,416–68,116 KiB. Tradeoff: creation plus insertion rose from 54.58–58.99 to 59.76–67.50 ms including evictions. Keep the memory bound. 497 renderer tests and both GPU workload gates passed.

### 2026-12-12 — Launcher and hover integration check after renderer changes

Release GPU shell build with allocation profiling, 16 codegen units, LTO off, AC. Four alternating fresh process pairs before the wallpaper and icon changes vs after the fallback cache bound. CPU paint at 2880×180 with 10 pinned and 300 installed apps. glass_first_open_profile (five opens per process) launcher median 7.40–10.59 → 5.71–8.84 ms. glass_dock_hover_animation_profile (three 60-frame runs at 16 ms pacing) median of run p90s 5.94–6.54 → 5.97–6.63 ms. Both ranges overlap. The app fixture uses empty icon paths and exercises fallback glyphs. It checks interaction regressions, not file icon performance. The GPU asset gates include 128 distinct translucent PNGs drawn as both images and icons.

### 2026-12-12 — Replace stale cached images on live frame updates

A renderer thread caches only the latest drawn snapshot per stream handle. Weak identity guards hits across publishes, and a paint after channel closure removes the entry. Outstanding draws retain their immutable images. The 32-entry and 32 MiB bounds remain. The regression test covers replacement, two streams, snapshot reuse, an older image still in flight and closure.

live_frame_residency_cost, release renderer-gpu, LTO off, 16 codegen units on AC. Eight alternating fresh process pairs with the suites finished. Publish and draw 64 consecutive 640×360 RGBA frames on one CPU surface. Thread-local cached bytes 29,491,200–29,491,200 → 921,600–921,600. Whole process peak RSS 44,360–44,996 → 16,052–16,476 KiB. Elapsed 61.02–125.82 → 48.02–89.27 ms. Each pair improved but ranges overlap. The renderer passed 498 tests and both GPU workload gates. The preceding integrated icon build passed 826 frontend runtime and 474 shell tests.

### 2026-12-12 — Avoid repeated QuickJS model conversion

QuickJS still executes, serializes and charges output on every entry. The dispatch, update, event and result bridge keeps one candidate hash per component for table models of 1–64 KiB. Only a repeat admits the exact serialized bytes. Reuse requires both identical bytes and the fingerprint of the last published Luau table, so nested edits force a fresh conversion. A changed model drops the copy. Service work drains even on hits. State sync also handles a plain record containing scalar fields and lists of flat records, including mlua array metatables. More complex shapes retain the serde fallback.

javascript_list_model_profile, release, LTO off, 16 codegen units on AC, pinned to CPU 6, four alternating fresh process pairs. Each process takes four samples of 100 actions per mode with 256 four-field rows. Rejected fingerprinting on every publication, which regressed changing-selection medians from 153.77–162.80 to 167.44–169.82 ms (baseline low sample 153.77 excluded by rounding in that comparison, see correction below). Deferring the fingerprint until a repeat brought that to 155.72–157.46 vs 153.49–154.56 ms. With record conversion and hash-only admission, unchanged medians 109.55–112.56 → 42.96–43.63 ms, changing selection 154.00–157.51 → 142.28–149.62 ms. Each process also verifies a nested row mutation. javascript_component_profile, same configuration, 2,000 alternating actions, URL tool 24.01–24.48 → 22.79–23.62 ms, codepoint reader 31.47–32.00 → 30.17–33.99 ms. 479 scripting tests passed.

Correction to “Avoid repeated QuickJS model conversion” above. The rejected always-fingerprint experiment's four baseline process medians for changing selection were 160.59, 160.75, 161.93 and 162.80 ms. The correct comparison is 160.59–162.80 → 167.44–169.82 ms. The 153.77 value belonged to a subsequent adaptive baseline. No samples were excluded. The final paired comparison is unchanged.

### 2026-12-12 — QuickJS model allocation verification

Same release binaries and 256-row javascript_list_model_profile as above, two fresh heaptrack captures per side in ABBA order, no CPU pinning. Whole process including mount, 400 unchanged actions, 400 selection changes and one nested write. Allocation events 7,671,471–7,674,955 → 5,502,729–5,514,212 and cumulative requested bytes 524,844,874–525,133,752 → 373,843,176–374,011,744. Peak live bytes slightly increased from 1,751,324–1,751,324 to 1,755,781–1,788,501. One final trace still showed 102,400 serde_json map nodes for decoding changed rows and another 102,400 for reading them back from Luau.

### 2026-12-12 — Transfer validated QuickJS models into state sync

A per-component slot hands the validated JSON to the next sync for 1–64 KiB table models. The slot is consumed even if the state matches. Only matching Luau fingerprints allow a transfer. Ambiguous numbers and reserved serde keys use the regular conversion. A regression test compares both matching and mutated tables with the mlua result, including arrays, empty objects and null. Reset clears the slot.

Release, LTO off, 16 codegen units on AC, pinned to CPU 6, four alternating fresh process pairs. javascript_list_model_profile, 256 four-field rows, per-process medians of four samples of 100 actions each. Before this series vs final, unchanged 109.90–111.29 → 43.11–45.35 ms, changing selection 154.76–157.02 → 121.96–129.15 ms. javascript_component_profile, 2,000 alternating actions, URL tool 24.18–24.94 → 23.32–23.72 ms, codepoint reader 31.73–32.64 → 30.40–31.46 ms.

Heaptrack on the list profile, two fresh processes per build in ABBA order without CPU pinning. Immediately before transfer vs with transfer, allocation events 5,488,393–5,500,032 → 4,242,954–4,274,651, cumulative requested bytes 373,063,486–375,008,298 → 287,499,782–288,358,791, peak live bytes 1,755,781–1,772,141 → 1,755,856–1,788,576. The initial baseline before the series is recorded above. Final scripting suite 480 passed. The integrated build immediately before transfer passed 479 scripting, 498 renderer, 826 frontend runtime and 474 shell tests.

### 2026-12-12 — Share theme defaults during style diagnostics

The diagnostic resolver retains an Rc of immutable defaults and replays its own diagnostics. Tests cover reuse, replay and node-local custom properties. Release GPU build with allocation profiling, LTO off, 16 codegen units on AC. Two fresh heaptrack traces per side in ABBA order, launcher_typing_profile CPU 1920×180, 300 apps, setup and 12 rounds typing “n 2” and backspacing. Within record_runtime_style_diagnostics_for_single_node, 201,249–201,249 → 43,969–43,969 allocations and 17,010,040–17,010,040 → 3,675,324–3,675,324 cumulative requested bytes. Whole process 1,767,757–1,767,949 → 1,610,649–1,610,655 allocations, 270,229,914–270,314,778 → 256,939,847–257,018,036 requested bytes and 24,033,157–24,062,157 → 24,028,270–24,045,246 peak live bytes.

Four alternating fresh process pairs, six rounds narrowing to 111 apps with 20 windowed rows. Final keystroke unchanged at 27,886 allocations and 3,513,417 requested bytes every time, 14.94–18.09 → 15.06–17.38 ms. settings_first_paint_profile, first of 12 CPU mounts at 1100×900, 164 nodes, requested bytes 12,408,584–12,442,072 → 12,393,728–12,426,832. No clear latency or peak memory change. Passed 371 element, 55 animation, 498 renderer, 109 compiler, 826 frontend runtime and 474 shell tests.

### 2026-12-12 — Reuse full_moon tokens for Luau member metadata

Collect dotted path spans while visiting the AST, require contiguous byte coverage before reusing them and stream the full_moon lexer for incomplete coverage. Index AST roots once to avoid repeated scans and duplicate strings. Tests cover comments, UTF-8 byte positions, indexed paths, declarations and unfinished repeated accesses. All 129 component tests passed. A temporary comparison over 200 module source files produced 179 Luau scripts. Member names, order and byte spans matched the original for all 716 outputs, including prefixes truncated at 1/6, 3/6 and 5/6 of each script at character boundaries.

Release on AC, LTO off, 16 codegen units. member_recovery_profile, CPU 6, four alternating fresh process pairs reporting medians of five batches of 20 parses of 256 local assignments with 512 dotted paths. Baseline 99.997–137.326 → 58.436–62.141 ms per batch. Intermediate streaming lexer alone 78.319–82.995 ms vs paired baseline 101.295–126.575 ms. Visitor reuse with linear duplicate scans 69.026–70.235 ms vs paired baseline 97.799–124.405 ms.

Two fresh heaptrack traces per side in ABBA order without CPU pinning. For all 100 synthetic parses both traces agreed exactly, 2,003,571 → 1,158,471 allocations, 952,779,472 → 767,893,975 requested bytes and 6,880,545 → 5,723,806 peak live bytes. The 716-output module comparison including file reads, component parsing and debug output used 1,948,745–1,948,773 → 1,834,787–1,834,842 allocations, 933,762,394–933,765,082 → 826,376,694–826,381,974 requested bytes and 33,599,956–33,599,956 → 28,052,219–28,052,219 peak live bytes. These workloads measure parsing, not an interactive frame.

Integrated parser follow-up, release GPU build with allocation profiling on AC, LTO off and 16 codegen units. Two fresh heaptrack traces per side, launcher_typing_profile CPU 1920×180, setup, 300 apps, 12 rounds typing “n 2” and backspacing. Stacks containing parse_script_impl recorded 47,109–47,109 → 38,494–38,494 allocations and 11,220,106–11,220,106 → 4,663,879–4,663,879 requested bytes. Whole process 1,610,649–1,610,655 → 1,602,033–1,602,059 allocations and 256,939,847–257,018,036 → 250,423,764–250,563,241 requested bytes. Peak live bytes overlapped at 24,028,270–24,045,246 → 24,038,646–24,042,990.

Integrated release suites passed 480 scripting, 371 elements, 55 animation, 498 renderer, 109 frontend compiler, 826 frontend runtime and 474 shell tests. Together with 129 component tests, 2,942 passed.

### 2026-12-12 — Synchronize sparse Luau record edits

The runtime compares scalar rows on the Luau stack before materializing up to four changed records in an equal-length list of at least 16 rows. The comparison borrows bytes only while strings remain on the stack. Edits are staged before publication. Shared snapshots use Arc copy-on-write. Holes, complex rows and dense changes still take full conversion. Full record conversion now uses mlua's for_each. Tests cover retained snapshots, item deltas, removals, nested fallback after an earlier edit, Unicode, embedded NUL, nonfinite numbers and invalid keys.

Release on AC, LTO off, 16 codegen units, luau_row_update_profile, 300 four-field rows. Four alternating fresh process pairs pinned to CPU 6 after a warmup, medians of five batches of 100 handler calls per case. One changed row 39.591–40.866 → 10.403–10.460 ms, all rows 39.480–39.817 → 33.879–34.229 ms. Two unpinned heaptrack traces per side in ABBA order over 500 sparse plus 500 dense calls, 3,620,148–3,620,149 → 1,826,652–1,826,653 allocations and 257,136,972–257,153,332 → 132,147,351–132,163,711 requested bytes. Peak live bytes essentially flat at 1,296,704–1,296,704 → 1,296,703–1,296,703.

Intermediate pair iteration added dense edit overhead, 39.427–47.121 → 41.139–42.224 ms in four pairs. Switching to for_each brought dense edits to 35.794–37.094 vs 39.990–40.626 ms, but temporary handles for unchanged string keys still dominated sparse edits at 28.052–28.280 vs 39.958–40.398 ms. Replacing only the comparison with raw stack reads avoided those handles. Initial timing of raw reads under concurrent suite load was noisy, 39.547–60.861 → 10.430–18.587 ms sparse and 39.772–61.187 → 34.852–54.161 ms dense.

GPU release with allocation profiling, same release settings. Two heaptrack runs per build in ABBA order on keyed_list_one_item_write_does_not_patch_clean_siblings, 8 and 256 keyed rows, one color edit per list on a 320×100 CPU raster after three settling paints. Initially skipping shared arrays left handler sync unchanged at 2,144 allocations and 205,324 bytes in every trace. Copy-on-write reduced that to 1,129 allocations and 181,533 bytes in both captures. Each edit patched one node. Whole test 76,128–76,128 → 75,113–75,114 allocations, 20,419,950–20,419,950 → 20,396,157–20,396,285 requested bytes. Four alternating launcher_typing_profile pairs (CPU 1920×180, six rounds of “n 2”, 300 apps narrowing to 111 and 20 visible rows) change list length, final key 27,886–27,887 → 27,886–27,886 allocations, 3,513,417–3,529,777 → 3,513,417–3,513,417 bytes, 8.58–9.48 → 9.11–10.39 ms under overlapping build activity. No launcher speedup established. Passed 483 scripting, 109 frontend compiler, 826 frontend runtime and 474 shell tests on rerun after an intermittent VM reclamation test failure.

### 2026-12-12 — Check Luau environment collection separately from allocator pages

thread_vm_reclaims_dropped_context_environments, GPU release with allocation profiling on AC, LTO off and 16 codegen units. A fresh thread VM, five waves of 64 components with individual arrays of 128 numbers. The old allocator growth check failed in 18/40 fresh processes before sparse row edits and 11/40 after. A diagnostic release build without allocation profiling failed 22/40. Across the 118 completed later-wave readings in that experiment, mlua allocator usage ranged from 1,238,928 to 1,484,328 bytes while Luau live bytes were 329,660–329,660. The former counts allocator pages. A weak-value probe requiring all environments gone after two collections failed 100/100. Following the handles for eight collections per wave showed all 64 payloads gone after one collection, 64 empty environments still present after two, and zero after three.

The test now checks each payload after one collection, allocator reclamation and the original 64 KiB growth bound on live Luau bytes after two, and weak environment references after three. All 100 fresh processes passed in the GPU release configuration, then 483 scripting tests passed. This changes test instrumentation only. No production collection or memory limit was changed.

### 2026-12-12 — Share resolved transition slices during frame capture

The October one-entry restyle experiment did not establish a speedup. A launcher trace now showed repeated 660-byte copies of 15-entry transition lists, including in FrameCapture::append. ComputedStyle holds an immutable Arc slice. Default styles share the same single entry. Axis changes detach through Arc::make_mut. The clone memory fixture counts exclusive transition storage only.

Release on AC, LTO off and 16 codegen units. transition_snapshot_profile on CPU 6 after warmup, four alternating fresh process pairs. Each process reports medians of five batches of 100 complete frame snapshots of a column and 512 boxes. Default one-entry styles 103.031–106.422 → 101.031–104.360 ms, 15 entries per box 87.346–88.557 → 83.358–84.903 ms. Only the longer list timings separated. This measures capture, not total frame time.

GPU release with allocation profiling, same release settings. Launcher CPU 1920×180, 300 apps with 20 visible rows narrowing to 111 results, launcher_typing_profile typing “n 2” for six rounds, four alternating fresh process pairs. Final key 27,886–27,887 → 27,272–27,272 allocations, 3,513,417–3,529,777 → 3,166,961–3,166,961 requested bytes, 8.53–14.55 → 8.52–14.43 ms. settings_first_paint_profile, first of 12 mounts, CPU 1100×900, 164 nodes, requested bytes 12,359,124–12,394,644 → 11,884,208–11,884,592. Timing overlapped during background compilation.

Two fresh heaptrack traces per side in ABBA order on the same launcher over setup and 12 typing rounds with backspaces. Process allocations 1,602,039–1,602,086 → 1,582,009–1,582,015, cumulative requested bytes 250,383,074–250,390,234 → 239,394,609–239,429,793, peak live bytes 24,031,700–24,077,988 → 23,168,710–23,189,014. Both captures agreed on frame capture append stacks at 53,984 → 50,069 allocations and 7,056,195 → 5,068,095 bytes. Transition vector clone stacks fell from 17,509 to 1,506 calls, 9,465,060 to 160,920 requested bytes. Remaining copies came from the shorthand parser cache. Both required GPU visual and frame-cost gates passed, plus 371 elements, 55 animation, 498 renderer, 109 frontend compiler, 826 frontend runtime and 474 shell tests.

### 2026-12-12 — Share parsed transition shorthands across style resolutions

The shorthand cache shares both immutable entries and independent longhand sources. Its 256-entry LRU also limits estimated key, list and source payloads to 256 KiB per thread. An isolation test applies a vertical control transform and longhand overrides to one of two cached styles and checks the other style and subsequent cache hits. Rust callers constructing ComputedStyle directly now supply Arc<[TransitionStyle]> and detach with Arc::make_mut for edits. CSS and module behavior is unchanged.

Before resolved slice sharing vs both changes together, GPU release with allocation profiling on AC, LTO off and 16 codegen units. Two unpinned fresh heaptrack traces per side in ABBA order, launcher_typing_profile CPU 1920×180 with 300 apps, setup, 12 rounds typing “n 2” and backspacing. Allocations 1,602,030–1,602,066 → 1,571,443–1,571,453, cumulative requested bytes 250,376,778–250,517,463 → 238,488,226–238,557,802 and peak live bytes 24,021,380–24,057,340 → 23,055,542–23,057,806. Identical counts within each pair under apply_transition_shorthand, 9,206 → 189 allocations and 495,785 → 10,294 requested bytes. No transition vector clone stacks remained.

Four alternating fresh process pairs pinned to CPU 6 without concurrent builds. Same launcher over 12 rounds, 300 apps narrowing to 111 with 20 visible rows. Final keystroke 27,886–27,886 → 26,978–26,983 allocations, 3,513,417–3,513,417 → 3,153,549–3,235,349 requested bytes. Per-process median narrowing time 14.70–15.75 → 14.00–16.05 ms. settings_first_paint_profile, 164 nodes at 1100×900 CPU, first of 12 mounts 12,359,124–12,359,508 → 11,809,177–11,810,073 requested bytes, 43.065–46.590 → 41.836–48.846 ms. Median requested bytes on mounts 1–11 were 7,529,793–7,653,617 → 6,958,373–7,025,637. No clear end-to-end timing improvement. Passed 372 element, 55 animation, 498 renderer, 109 frontend compiler, 483 scripting, 826 frontend runtime and 474 shell tests. Required gpu_workload_visual_match_gate and gpu_workload_frame_cost_gate passed on the RTX 4060 Laptop GPU and Radeon 780M.

### 2026-12-12 — Emit template children into the destination list

Compiler tree construction now writes directly into each parent's children. Control flow and repeated bodies append fragments. Identity and accessibility annotations are limited to the appended range. Surface slots retain their wrapper semantics. Reserving every possible child initially saved more on the launcher but could leave a large empty buffer for a loop containing only a hidden conditional. Final reservations count guaranteed children and virtual spacers. Added tests for fragment order, seven distinct keys around a missing branch, and zero reserved row capacity for 128 hidden iterations.

Release GPU with allocation profiling on AC, LTO off, 16 codegen units. Four alternating fresh process pairs pinned to CPU 6. launcher_typing_profile, 12 rounds of “n 2”, 300 apps narrowing to 111 with 20 visible rows on a 1920×180 CPU raster. Last narrowing key 26,978–26,978 → 26,663–26,663 allocations, 3,153,549–3,153,549 → 2,857,349–2,857,349 requested bytes. Per-process median time 10.40–18.75 → 9.80–12.05 ms with background compilation. settings_first_paint_profile, first of 12 mounts at 1100×900 CPU, 164 nodes, requested bytes 11,809,305–11,843,801 → 11,477,265–11,478,033. The initial reserve-all variant measured 3,153,549–3,218,989 → 2,800,109–2,800,109 bytes on the narrowing key and 11,809,177–11,809,561 → 11,518,177–11,519,073 on Settings in four separate pairs.

Two fresh unpinned heaptrack traces per side, ABBA order, same launcher including setup, typing and backspaces. Process allocations 1,571,396–1,571,494 → 1,562,419–1,562,598, requested bytes 238,608,114–238,668,418 → 230,210,088–230,312,147, peak live bytes 23,059,902–23,095,278 → 23,069,983–23,082,047. Peak and timing ranges overlap. Passed 111 compiler, 483 scripting, 826 frontend runtime and 474 shell tests.

### 2026-12-12 — Reuse live deferred event bindings and compiled expression handles

Luau event calls lower to functions whose arguments run at dispatch. Their cache key already includes the compiled source and serialized locals. A live match can return before creating another function. Function references still evaluate and track changes, including nil and self-event channels. Callback misses and reference watches now share the expression handle and versioned member-read synchronization with template evaluation. The new regression checks distinct loop arguments, dispatch and invalidation on reload.

Release on AC, LTO off, 16 codegen units. deferred_list_binding_profile, four alternating fresh process pairs pinned to CPU 6 after warmup. Medians of five batches of 100 frames binding 20 calls each, retaining the previous frame until the replacement exists. Repeated same 20 two-field records 10.707–15.845 → 1.717–2.164 ms. Alternating two disjoint windows 15.214–20.601 → 11.782–14.187 ms. The early lookup alone improved retained rows from 10.802–16.956 to 1.768–2.407 ms but rotating rows overlapped at 15.391–22.129 → 15.441–19.406 ms. Two unpinned fresh heaptrack traces per side, ABBA, both modes together, baseline vs final 554,484–554,497 → 243,757–243,766 allocations, 32,111,392–32,324,072 → 15,156,499–15,303,739 requested bytes. Peak live bytes slightly higher at 864,027–864,027 → 864,471–864,476.

Integrated release GPU with allocation profiling, same release settings, launcher_typing_profile CPU 1920×180, 300 apps narrowing to 111 with 20 visible rows typing “n 2”. Four alternating fresh process pairs pinned to CPU 6, 12 rounds. Final keystroke 26,663–26,663 → 25,881–25,881 allocations, 2,857,349–2,857,349 → 2,834,227–2,834,227 requested bytes. Final key time 10.57–11.28 → 11.29–12.45 ms, slower in all four pairs. Rechecked in 12 alternating fresh pairs at 16 rounds after suites settled. Final key 9.56–12.46 → 9.34–12.13 ms, faster in six pairs. Per-process median narrowing time 9.15–13.90 → 11.20–13.85 ms, median paired difference −0.25 ms. Median input time 0.75–1.20 → 1.05–1.20 ms. Last tree build 3.428–5.444 → 3.213–4.832 ms. No consistent end-to-end change. Two fresh unpinned ABBA traces of the 12-round workload including setup and backspaces, allocations 1,562,597–1,562,618 → 1,537,033–1,537,100, requested bytes 230,228,136–230,356,595 → 229,209,352–229,463,128, peak live bytes 23,067,879–23,070,207 → 22,935,017–23,019,177. Passed 484 scripting, 111 compiler, 826 frontend runtime and 474 shell tests.

## 2026-12-12 — CSS reference paths in the shared style resolver

The first two names in the active path now use inline slots and short names use inline string storage. Deeper paths and long names spill. The short_reference_paths_stay_inline_and_spilled_cycles_keep_full_names test checks both inline representations and the exact deduplicated diagnostic after spilling. Depth and step limits are unchanged.

Release GPU build with allocation profiling, LTO off, 16 codegen units. Two unpinned fresh heaptrack traces per version in ABBA order of launcher_typing_profile on the CPU surface at 1920×180, 12 rounds typing “n 2” and backspacing with 300 apps narrowing to 111 and 20 visible rows, including setup. ResolutionContext::enter stack allocations 23,503–23,503 → 0–0 and requests 1,037,690–1,037,690 → 0–0 bytes. Whole trace 1,537,019–1,537,042 → 1,513,557–1,513,597 allocations, 229,518,221–229,520,765 → 228,330,077–228,359,538 requested bytes. Peak live bytes rose slightly from 22,920,305–22,932,713 to 23,017,272–23,063,592. This reduces allocation traffic without demonstrating a peak memory win.

## 2026-12-12 — Reserve a guaranteed child for a two-sided conditional

The compiler now counts one child for a conditional when both branches directly emit at least one unconditional child. Looking only one level deep bounds the work on nested templates. The conditional_between_siblings_reserves_its_guaranteed_child test checks a three-child row fits three slots. The 128-iteration hidden loop still reserves zero slots.

Combined with the preceding CSS change versus the baseline before both, same release GPU allocation-profiling build and 12-round CPU launcher_typing_profile workload, two fresh heaptrack traces per version in ABBA order. WidgetNode vector grow_one calls 654–654 → 25–25 and associated requests 2,985,120–2,985,120 → 324,000–324,000 bytes. Including all initial reservations and unrelated work, 1,537,013–1,537,028 → 1,512,908–1,512,935 allocations, 229,175,448–229,262,960 → 226,382,082–226,495,794 requested bytes and 22,994,649–22,997,161 → 22,755,832–22,777,640 peak live bytes. The renderer passed gpu_workload_visual_match_gate and gpu_workload_frame_cost_gate with the updated style resolver.

Timing check on CPU 6 in 12 alternating fresh pairs, same profile with 16 rounds per process and typing stages enabled. Final narrowing key 25,881–25,881 → 25,056–25,058 allocations and 2,834,227–2,834,227 → 2,732,871–2,765,591 requested bytes. Per-process median narrowing time 11.30–13.90 → 12.30–13.75 ms, median paired difference +0.125 ms, faster in five pairs. Final sampled key 9.16–12.69 → 9.10–13.91 ms, faster in three pairs. Rechecked six fresh sets rotating all three builds. Per-process median narrowing time 11.70–12.80 ms baseline, 12.00–13.60 CSS only and 11.45–12.90 combined, with medians of 12.125, 13.00 and 12.60 ms respectively. Retained for lower allocation traffic. Timing leans slower and needs follow-up. Passed 373 elements, 112 frontend, 826 frontend runtime and 474 shell tests on the combined build plus 484 scripting, 55 animation and 498 rendering tests on the CSS build.

## 2026-12-12 — Reuse compiler identity validation and borrow live keys

The compiler already checked the complete tree before layout. Its accessibility normalization now reuses that check. The deferred_tree_checks_each_identity_once_before_normalization test requires four validation visits for the four-node deferred surface. The shared validator retains borrowed keys for its traversal and owns only duplicate-key error strings. The 2026-09-30 rejected experiment measured audio poll latency with a different hasher. This change keeps randomized hashing and targets the allocation traffic observed during structural typing.

Release GPU build, allocation counters off, LTO off and 16 codegen units. Two unpinned fresh heaptrack traces per version in ABBA order of launcher_typing_profile, CPU 1920×180, 12 rounds typing “n 2” and deleting it, 300 apps narrowing to 111 with 20 visible rows including setup. Validation allocations 13,688–13,688 → 1,605–1,605 and requested bytes 2,533,157–2,533,157 → 1,471,464–1,471,464. Whole replay 1,512,888–1,512,968 → 1,500,820–1,500,868 allocations, 226,459,439–226,587,503 → 225,203,086–225,213,974 requested bytes and 22,757,770–22,796,330 → 22,843,154–22,860,154 peak live bytes. This does not establish a peak memory improvement.

Exploratory launcher timing on CPU 6 while a build ran on other cores, 12 alternating fresh pairs at 16 rounds. Per-process median narrowing time 10.50–11.60 → 10.50–12.20 ms. Last tree build 3.411–5.073 → 3.485–4.894 ms. Paired median differences −0.175 and −0.214 ms respectively. The ranges overlap.

## 2026-12-12 — Share complete theme variable sets on empty inheritance

Theme defaults own the immutable custom property set and its fingerprint. A node with no inherited variables starts from that set. A local change still detaches through VariableScope. The diagnostic_custom_properties_stay_local_to_the_node test now checks pointer equality for both unmodified nodes around a detached override.

Compared with the baseline before both the validation and variable changes, same release GPU build without counters, same 12-round CPU launcher_typing_profile workload, two fresh heaptrack traces per version in ABBA order. Variable insertion allocations 19,734–19,734 → 0–0 and requests 2,749,344–2,749,344 → 0–0 bytes on this workload. Whole trace 1,512,919–1,512,966 → 1,481,177–1,481,190 allocations, 226,483,327–226,504,103 → 222,534,948–222,701,273 requested bytes and 22,783,114–22,793,194 → 22,670,696–22,777,224 peak live bytes.

Combined changes, same release settings with counters off. On CPU 6 after builds and suites settled, 12 alternating fresh pairs of 16 rounds with typing stages enabled. All 192 narrowing keys per version had 1,028–1,028 → 792–792 validation visits. Per-process median narrowing time 10.60–14.15 → 9.90–13.15 ms, median across processes 12.45 → 11.775 ms, median paired difference −0.375 ms and eight faster pairs. Last tree build 2.829–5.539 → 2.637–5.382 ms. For settings_first_paint_profile, 1100×900 CPU, 164 nodes, six alternating fresh pairs on CPU 6, first of 12 mounts 39.275–42.672 → 38.331–44.072 ms, median of subsequent mounts 10.823–11.874 → 11.156–12.038 ms. No consistent Settings timing change.

484 scripting, 373 elements, 55 animation, 498 render, 113 compiler, 825 frontend runtime and 473 shell tests passed on the combined build. During the first runtime suite with concurrent heap tracing, audio_volume_is_not_built_while_hidden_and_patches_without_rebuild_when_shown exceeded its 600-frame settling limit and liquid_glass_launcher_keeps_results_viewport_with_many_apps differed at (548,94) on step 3. Both passed in isolation and again in a complete two-thread runtime suite. Cause unconfirmed. gpu_workload_visual_match_gate and gpu_workload_frame_cost_gate passed, with frame costs checked on Radeon 780M and RTX 4060 Laptop.

## 2026-12-12 — Share retained widget attributes across live and captured frames

AttributeMap shares the sorted entries and detaches on writes. Frame records store that map directly, avoiding a second outer Arc. Shared clears discard the buffer, and consuming iteration unwraps a unique vector or clones a shared one. frame_snapshots_share_attributes_until_the_live_node_changes checks reference sharing and the old and new frames' text after a write. retained_attributes_detach_only_on_writes covers unchanged sets, missing removal, occupied entries, typed mutable access, clearing and owned iteration. The legacy deep-clone benchmark explicitly copies attributes.

Release GPU build, allocation counters off, LTO off, 16 codegen units. Two unpinned fresh heaptrack traces per version in ABBA order of launcher_typing_profile, CPU 1920×180, 12 rounds typing “n 2” and deleting it, 300 apps narrowing to 111 with 20 visible rows including setup. FrameCapture allocations 50,069–50,069 → 27,725–27,725 and requests 5,068,095–5,068,095 → 4,192,566–4,192,566 bytes. Whole replay 1,481,139–1,481,194 → 1,442,007–1,442,090 allocations, 222,633,212–222,827,521 → 221,145,928–221,148,216 requested bytes and 22,688,384–22,698,456 → 22,484,133–22,512,341 peak live bytes.

dirty_semantic_finalization_benchmark on CPU 6 in four alternating fresh pairs, same release settings, 1,025 nodes toggling one leaf's focus over 100 frames. Full normalization and capture 304.79–544.77 → 300.61–317.75 ms and scoped updates 14.29–21.64 → 14.25–16.22 ms. The first baseline run was unusually slow and the ranges overlap.

On CPU 6 with stages enabled, 12 alternating fresh pairs of 16 launcher rounds. Per-process median narrowing time 7.75–12.80 → 10.00–11.75 ms, median across processes 11.275 → 10.40 ms, faster in ten pairs. Last sampled key 6.94–11.42 → 8.15–10.24 ms, faster in only three pairs. Last tree build 2.347–4.487 → 2.899–4.449 ms. No consistent single-key improvement. settings_first_paint_profile, CPU 1100×900, 164 nodes, six alternating fresh pairs on CPU 6. First of 12 mounts 37.335–44.594 → 39.942–44.306 ms and median subsequent mounts 11.562–12.324 → 10.612–11.627 ms. Both GPU gates and cow_widget_tree_clone_beats_legacy_deep_clone passed.

## 2026-12-12 — Consume worker readiness in the draining poll

The poll expression short-circuited when its drain found work. The drain had already set the completion flag, so the next poll reported the same completion again. Glyph raster, icon resolution, icon raster and image decode polling now drain and atomically take the flag. Drains during painting still leave it set for the shell. This removes a reason for another 1 ms fallback poll when the shell has no completion waker. The regular waker path already ignores pending flags when choosing the dispatch timeout.

Release renderer GPU, allocation counters off, LTO off and 16 codegen units. Four fresh isolated runs per version of icon_raster_worker_transfers_svg_variant_to_cache, one 8×8 SVG raster and a second poll with no work. Duplicate positive polls per job 1–1 → 0–0. The test also checks the cached variant and pending state. No whole-shell latency inference.

Final combined release checks after attribute sharing, paced Settings test and resource polling changes passed 484 scripting, 375 elements, 55 animation, 498 render, 113 compiler, 825 frontend runtime and 473 shell tests. gpu_workload_visual_match_gate and gpu_workload_frame_cost_gate passed, with frame costs checked on Radeon 780M and RTX 4060 Laptop. One live_glass_replay on the GPU with temporary configuration and simulated services passed with 20 HoverChange and 220 AnimationOnly dock frames and zero node-visit outliers. This is a correctness observation, not a latency comparison.

## 2026-12-12 — Share keyframe lists and immutable computed style defaults

ComputedStyle now shares the default keyframe list, empty paint-part map and default font name. Rust callers setting the public animations field now supply Arc<[AnimationStyle]> and detach with Arc::make_mut when writing. The parser still returns a Vec. shared_animation_defaults_detach_for_local_longhands checks pointer sharing and local edits, including empty-list recovery. The clone benchmark counts exclusive animation storage.

Release GPU, LTO off, 16 codegen units, allocation counters off. Two unpinned fresh heaptrack traces per version in ABBA order of launcher_typing_profile, CPU 1920×180, 12 rounds typing “n 2” and deleting it, 300 apps narrowing to 111 with 20 visible rows including setup. Stacks containing AnimationStyle 21,146–21,146 → 3,836–3,836 requests, 1,321,893–1,321,893 → 536,920–536,920 bytes. Whole replay 1,442,000–1,442,021 → 1,408,932–1,408,961 allocations, 220,789,475–221,014,952 → 219,072,772–219,090,385 requested bytes, 22,479,853–22,544,197 → 22,354,202–22,357,034 peak live bytes.

CPU 6, 12 alternating fresh pairs of 16 rounds with typing stages enabled. Per-process median narrowing time 8.65–11.95 → 10.25–12.00 ms, median paired difference +0.075 ms, five faster pairs. Final sampled key 7.56–10.43 → 7.88–9.64 ms. settings_first_paint_profile, CPU 1100×900, 164 nodes, six alternating fresh pairs, first of 12 mounts 39.374–41.425 → 38.850–41.958 ms, subsequent mount medians 11.448–12.087 → 11.202–12.004 ms. dirty_semantic_finalization_benchmark, four alternating fresh pairs, 1,025 nodes, 100 leaf-focus frames. Full 296.65–345.71 → 285.14–305.82 ms and scoped 14.47–15.90 → 14.62–14.97 ms. No consistent end-to-end speedup. Passed both GPU gates and 376 elements, 484 scripting, 55 animation, 498 render, 113 compiler, 825 frontend runtime and 473 shell tests.

## 2026-12-12 — Move retained scalar records across ordered Luau list size changes

For uniquely held arrays, the runtime looks for an ordered subset when both lists have at least 16 rows and lengths differ. It checks full scalar records before moving values, converts insertions before touching state, and reports a structural change. Edits that break the subsequence, snapshots sharing the old array, proxies, holes, metatables and complex records retain the conversion fallback. filtered_records_move_without_mutating_other_snapshots checks the same string allocation survives both directions and verifies structural invalidation, retained snapshots and edited text. resized_records_require_an_ordered_subset_and_validate_insertions exercises malformed insertions, reordering and holes.

Release scripting library tests, LTO off, 16 codegen units, counters off. luau_filtered_list_profile on CPU 6, six alternating fresh pairs after one warmup pair, per-process medians of five batches of 100 cycles narrowing 300 four-field rows to the 150 even IDs and restoring the original list. 56.536–58.431 → 31.566–32.484 ms per batch. For luau_row_update_profile, same protocol with 100 handlers per batch, changing one of 300 rows 10.469–10.759 → 10.391–10.903 ms, changing all rows 39.657–41.486 → 39.025–40.278 ms. Two unpinned fresh heaptrack traces per version in ABBA order of all 500 filter cycles including setup, allocations 2,715,959–2,715,959 → 915,963–915,963, requests 190,319,953–190,319,953 → 72,101,009–72,101,009 bytes, peak live 1,171,793–1,171,793 → 1,075,096–1,075,096 bytes.

The isolated change did not reach the shell initially. Integrated release GPU, counters off, LTO off, 16 codegen units. In two fresh ABBA traces per version of launcher_typing_profile on the 1920×180 CPU surface, 12 rounds typing “n 2” and deleting it, 300 apps narrowing to 111 with 20 visible rows including setup, record_fields still accounted for 98,760–98,760 allocations and 4,606,398–4,606,398 bytes on both sides. On CPU 6 in 12 alternating fresh pairs of 16 rounds with stages enabled, per-process median narrowing time 7.80–11.55 → 10.00–12.20 ms. The full script state clone and old effect inputs could keep a list shared while the callback published a replacement.

Releasing stale runtime state after a handler and retiring inputs of an effect once it is due still left 98,760–98,760 record_fields requests across two fresh traces. The direct-source expression cache also held the array. When the source length changes, the runtime now drops its cached value and preserves tracked dependencies. rerunning_filter_releases_its_previous_record_snapshot checks a cached template expression and a reactive filter together.

Same integrated workload versus the pre-filter baseline, two fresh ABBA traces per version. record_fields requests 98,760–98,760 → 47,700–47,702, 4,606,398–4,606,398 → 2,223,897–2,224,953 bytes. Whole replay 1,408,965–1,408,965 → 1,355,327–1,355,351 allocations and 219,169,761–219,232,721 → 216,378,396–216,573,985 requested bytes. Peak live 22,348,858–22,351,090 → 22,349,447–22,436,847 bytes, no peak reduction. The first 12 alternating 16-round pairs with stages on CPU 6 partially overlapped compilation of a scripting test. Per-process median narrowing time 7.65–12.95 → 6.90–13.85 ms, last sampled key 7.34–14.51 → 6.56–14.96 ms.

Final run without concurrent builds or suites, same launcher workload and 12 alternating 16-round pairs. Per-process median narrowing time 9.90–11.15 → 6.75–11.70 ms, medians 10.80 → 10.575 ms and seven faster pairs. Median input time 0.90–1.20 → 0.70–1.10 ms, nine faster pairs. Final sampled key 8.20–13.21 → 7.30–9.92 ms with six faster pairs. No consistent end-to-end win. Repeated the scripting protocol with all changes. Filter cycles 56.314–57.809 → 32.417–33.882 ms, sparse 10.389–10.460 → 10.380–10.501 ms and dense 39.409–40.764 → 39.605–42.609 ms. The full scripting run with the compiled expression regression passed 487 tests. Integrated tests passed 376 elements, 55 animation, 498 render, 113 compiler, 825 frontend runtime, 473 shell and both GPU gates.

### 2026-12-12 — Shared rounded coverage under partial damage

Cache shape-local atlas transforms and sources together, account for the inline sprite storage in the coverage budget, and draw the cached region and bands in the same coordinate system. Omit the shape clip only for an integral translation and an uncut shape. A conservative damage bound contained in the full-coverage region can use a solid rectangle. Skip atlas submission when all sprites miss that bound. The new pixel test compares the entire output including transparent pixels outside eight damage rectangles for three shapes and four vertical translations.

Release GPU-enabled render library, LTO off, 16 codegen units, counters off. CPU 6, rounded_partial_replay_profile, 800×600 RGBA raster, translucent 240×96 radius-16 fill, six alternating fresh pairs after a warmup pair. Ranges of process medians of five batches of 2,000 draws after priming each clip. Interior 140×18 damage 10.783–11.015 → 6.110–6.220 ms, 40×40 corner 15.360–15.592 → 15.378–16.321 ms, full canvas 62.000–62.680 → 62.093–64.508 ms. No speedup claimed for corner or full paints. Two fresh unpinned heaptrack runs each in ABBA order, 30,003 draws per run. Both runs identical per binary at 680,864 → 510,846 allocation requests, 186,598,454 → 131,752,890 cumulative requested bytes, 2,030,270 → 2,030,174 peak live bytes. Peak effectively unchanged.

Rejected rebuilding filtered sprite lists on the stack each draw. Same protocol, interior 10.824–10.991 → 9.166–9.317 ms, corner 15.454–15.587 → 15.540–17.752 ms, full 62.497–62.905 → 63.340–64.595 ms. Adding the interior shortcut alone still cost 62.119–63.192 → 62.861–63.504 ms full. Translating the canvas with per-draw staging gave 62.108–62.860 → 63.007–65.981 ms full. Caching sprite data while retaining the redundant clip gave 62.211–62.551 → 62.551–63.038 ms full.

Integrated GPU-enabled release, same build settings. CPU launcher_typing_profile replay, 1920×180, 300 apps narrowing to 111 with 20 visible rows, query "n 2". Twelve alternating fresh pairs of 16 rounds on CPU 6 with stages enabled. Median narrowing key per process 9.65–11.85 → 10.30–11.95 ms, medians 10.90 → 10.925 ms, four faster pairs. No end-to-end latency improvement. Two fresh unpinned heaptrack runs per side in ABBA order, 12 rounds each. Both traces per side agree on rounded::draw stacks at 12,341 → 9,619 requests and 6,315,841 → 5,915,577 requested bytes. Whole replay 1,355,314–1,355,344 → 1,352,618–1,352,682 requests, 216,569,764–216,773,505 → 216,228,661–216,473,816 requested bytes, 22,344,631–22,416,159 → 22,341,507–22,371,979 peak live bytes. Passed 499 active renderer tests, gpu_workload_visual_match_gate and gpu_workload_frame_cost_gate.

Integrated frontend runtime and shell suites passed 825 and 473 active tests respectively.

### 2026-12-12 — Index semantic token namespaces and skip unused default names

Module manifest validation checks the exact first canonical segment against a once-built set derived from the bundled semantic contract. Theme default iteration checks whether a default exists before formatting its name. Of 214 bundled roles, three have defaults. Regression coverage checks local extensions to every contract role's group and nearby legal module names.

Release theme and module libraries, LTO off, 16 codegen units, counters off. theme_validation_profile on CPU 6, six fresh alternating pairs after a warmup pair, process medians of five batches after one discarded batch. 1,000 successful checks across 100 distinct local keys 90.774–91.739 → 0.188–0.196 ms. 100 complete default iterations 8.825–8.932 → 0.115–0.128 ms. These are warm loops.

Integrated release GPU-enabled launcher_typing_profile with the same compiler settings, two unpinned fresh heaptrack traces per side in ABBA order, 12 rounds of "n 2" narrowing 300 apps to 111 with 20 visible rows on a 1920×180 surface. Whole process including catalog setup 1,352,596–1,352,622 → 1,303,280–1,303,285 allocations and 216,004,736–216,356,088 → 214,567,691–214,686,792 requested bytes. Peak live 22,348,163–22,438,923 → 22,366,643–22,446,083 bytes. No peak or typing speed improvement claimed.

### 2026-12-12 — Avoid unnecessary provider event ASTs and measure graph loading

The backend event diagnostic requires a Luau method whose identifier is exactly `fire`. Skip its parser thread when that substring is absent, retaining full_moon for every candidate including calls separated by trivia. Twenty of 29 repository backend scripts lack the substring. Tests cover a different method, a longer identifier, comments, strings and a method on a new line.

Release module library, LTO off, 16 codegen units, counters off. shipped_module_graph_loads_repo_module_fixture loads the repository config and modules including diagnostics. Wall time including process start and exit on CPU 6, eight fresh groups alternating forward and reverse order after a warmup group, warm filesystem. Original → theme changes only → theme plus backend scan. 385.051–402.948 → 357.194–367.665 → 335.175–352.248 ms, medians 393.845 → 361.262 → 347.504 ms. Each step faster in all eight groups.

Same graph, unpinned fresh heaptrack ABBA pairs for each change. Theme changes 1,864,239–1,864,345 → 1,074,101–1,074,119 requests, 454,115,250–454,126,698 → 430,224,758–430,225,718 requested bytes, 34,012,438–34,302,296 → 33,364,503–33,835,200 peak live bytes. Backend scan on top 1,074,087–1,074,151 → 1,005,179–1,005,193 requests, 430,222,994–430,225,776 → 373,724,908–373,728,692 requested bytes, 32,285,963–34,320,035 → 32,110,475–34,492,691 peak live bytes. No consistent peak reduction. Final suites passed 61 theme and 388 module tests.

### 2026-12-12 — Collect digest paths during module validation

The digest gathers relative paths in the existing validation traversal, moves sorted names into the stamp list and keeps the separate metadata check before memo lookup. Excluded directories are validated in full. Regression tests cover nested exclusions, a regular file called target, sidecar and manifest differences for source and tree digests, and a symlink added to an excluded directory after caching.

Release module library, LTO off, 16 codegen units, counters off, CPU 6. settled_tree_digest_profile, 128 settled 27-byte files in 16 groups, six alternating fresh pairs after a warmup pair, per-process medians of five batches of 40 memo hits after one discarded batch. 44.650–45.081 → 27.568–27.835 ms. shipped_module_graph_loads_repo_module_fixture on the repository config and modules including process startup and exit, eight alternating fresh pairs after one warmup pair. 340.031–349.827 → 326.221–344.369 ms, medians 346.289 → 339.799 ms, all eight pairs faster. Same graph in unpinned fresh heaptrack ABBA runs, 1,005,113–1,005,170 → 999,264–999,297 requests and 373,739,181–373,740,961 → 360,259,003–360,267,351 requested bytes. Peak live 32,757,116–33,008,061 → 32,060,971–34,465,183 bytes, no consistent reduction. All 390 active module and 61 theme tests passed.

### 2026-12-12 — Avoid unrelated component parsing in interface event diagnostics

Only the interface subscription check skips parsing when no colon could introduce an on or subscribe method. Keep potential comments after a colon as candidates and use the component parser for every positive determination. The filter retains 26 of 167 repository .mesh files when applied to the full corpus. Regression tests compare the diagnostic against unfiltered parsing on all 167, including separate cases for spaces, newlines and block and line comments. 392 module and 61 theme tests passed.

Release module library, LTO off, 16 codegen units, counters off. shipped_module_graph_loads_repo_module_fixture on the repository config and modules including process startup and exit, CPU 6, eight fresh alternating pairs after a warmup pair. Compared with the validated digest walk already enabled, 333.406–353.867 → 247.901–255.256 ms, medians 342.087 → 251.071 ms, eight faster pairs. Same graph in unpinned fresh heaptrack ABBA runs, 999,290–999,291 → 716,549–716,571 requests and 360,258,707–360,261,565 → 266,263,465–266,266,891 requested bytes. Peak live 32,534,172–34,585,952 → 32,048,699–32,113,204 bytes.

Combined validated digest walk and interface event filter against the build preceding both changes, same graph and protocols. 339.155–349.421 → 242.100–256.129 ms, medians 343.333 → 250.371 ms, eight faster pairs. 1,005,186–1,005,228 → 716,498–716,528 allocation requests, 373,741,161–373,741,325 → 266,253,745–266,257,559 requested bytes, 32,332,304–34,488,782 → 32,438,573–32,589,811 peak live bytes. No consistent peak reduction.

### 2026-12-12 — Launcher view switching with 300 apps

Measured the real Liquid Glass dock in the unoptimized frontend runtime test
profile with debug info. Two fresh unpinned test processes per revision,
1920×180 host, four pinned apps, 300 synthetic apps using fallback glyphs.
After 600 ms, ran two grid → list → grid rounds with 450 ms between changes.
Timed direct view activation through the first parent paint including theme
and text checks. This excludes compositor presentation. No performance gate.

| Switch | Before (ms) | After (ms) |
| --- | ---: | ---: |
| First grid → list | 286.868–302.760 | 145.555–154.282 |
| Second grid → list | 59.412–63.671 | 67.338–69.208 |
| List → grid | 70.271–74.855 | 67.795–77.060 |

Declaring the list pitch alone retained 123 rows. Using it for initial
sizing still retained 35 until the runtime narrowed the window to the
measured viewport. Settled counts were eight rows or 20 grid cells as
before. Repeat list switches took slightly longer in these samples.

### 2026-12-12 — Keep unrelated scripts out of graph discovery

A class:on-selected directive in the settings preferences template triggered full component parsing during interface event discovery. Use the existing component block scanner to isolate Luau scripts for candidate sources and stream full_moon tokens to detect method names. Lexer errors defer to normal parsing. Only a validated component with resolved proxy metadata can report a subscription. Separately, entrypoints without the opening prefix for a props block cannot supply a derived settings schema. Skip that parse too. Both paths avoid populating the parse memo with cold files. First use may now pay the parse cost for files previously cached incidentally.

Release module library, 16 codegen units, LTO off, counters off. shipped_module_graph_loads_repo_module_fixture loads the repository config and modules including process startup and exit. Eight alternating fresh pairs on CPU 6 after one discarded pair, filesystem warm. Memory is from two unpinned fresh heaptrack traces per side in ABBA order. Early event-filter comparison before fixing the unrelated Profile Switcher theme warning, 269.954–293.250 → 202.827–217.684 ms, medians 276.962 → 204.735 ms. 717,402–717,435 → 513,817–513,868 requests, 266,339,495–266,340,943 → 188,290,266–188,291,836 requested bytes, 32,062,706–32,558,839 → 14,985,136–15,744,725 peak live bytes.

Final checkout, same workload and protocol. Adding the missing-props shortcut to the event filter gave 198.158–216.558 → 156.474–160.982 ms, medians 202.028 → 159.643 ms. 513,859–513,878 → 364,523–364,576 requests, 188,300,158–188,305,056 → 135,785,522–135,786,212 requested bytes and 14,802,802–14,867,258 → 13,683,135–13,683,501 peak live bytes.

Both changes together against the original build using the same final module sources gave 265.187–284.782 → 153.518–171.114 ms, medians 269.403 → 156.702 ms. All eight pairs faster. 717,411–717,443 → 364,528–364,626 requests, 266,350,392–266,352,056 → 135,780,880–135,840,080 requested bytes and 32,142,419–32,488,883 → 13,681,849–13,682,539 peak live bytes. This measures graph loading only. 130 component tests and 392 module tests passed including comparison with unrestricted parsing of shipped files.

## 2026-12-13 — Paint-only binding patches keep interaction state

A binding patch that changed only paint-class attributes still refreshed
focus scopes and pruned interaction targets. A bars `shape` bound to a service
field beside 1,024 sibling buttons walked 4,102 `focus_scope_refresh` nodes and
one `interaction_reconcile` per frame before, 0 and 0 after
(`shape_value_patches_keep_interaction_targets_and_match_full_paint`, release,
pixel parity with a forced full build; the first patched frame after priming
still lays out). In a release-profiling headless Glass session playing real
audio (cava at 30 Hz, GPU path) `open_focus_scopes` was 4.4% and
`NodeEligibility::local` 5.6% of the shell thread before the change; no
end-to-end measurement after it yet.

## 2026-12-13 — Idle CPU per profile and a stepped radar contact

Headless sway, GPU path, 1920×1080, release build, 20 s idle after a 10 s
settle, one session switching through profiles: amber-crt 2.1%, ledger 2.2,
gruvbox-folio 2.2, paper 1.2, prose 1.2, glass 2.0, zenith 1.6, meridian 1.0,
halo 0.9, orbit 1.1, desk 0.8, bubblegum 1.8, observatory 9.4, prism 4.8,
phosphor 28.6. Phosphor's active radar contact pulsed with a continuous
`ease-out` keyframe animation and repainted every frame; `steps(8)` over the
same 2.4 s took the profile to 5.2% (one session, 20 s windows). The 72-step
sweep was not the cost. RSS in that session grew 247 → 377 MB across the 15
switches.

## 2026-12-13 — Memory after opening the debug inspector

Headless Glass, release: RSS 219–228 MB settled, 341–343 MB after opening and
closing the debug overlay, 274–302 MB after four profile switches. Heaptrack on
the profiling build (SIGKILL at the end of each run so "leaked" is the live
heap) left less live heap with the overlay cycle (86 MB) than without (101 MB):
the growth is free memory glibc keeps, not retained objects. A fixed
`glibc.malloc.mmap_threshold=131072` changed nothing (216/337/264 MB).

## 2026-12-13 — Invisible surfaces stop painting at 20 fps

The shell painted anyway when a frame callback had not arrived within 50 ms.
Compositors withhold callbacks from surfaces nobody can see, so a covered
desktop kept painting the Glass spectrum at up to 20 fps. Each commit made
while the previous callback is still pending now doubles the wait, up to
800 ms; any callback resets it. Headless sway, GPU path, release, Glass with
real audio through cava at 30 Hz, a full-screen foot window covering the
desktop, 15 s windows, one session: covered 13.3% → 4.3–4.9% CPU; uncovered
19.2% → 15.3% and 14.4% after the window closed, with the spectrum drawing
again (`withheld_frame_callbacks_lengthen_the_wait_to_a_bound`).

## 2026-12-13 — Correction: phosphor idle CPU and all-profile idle table

The phosphor figure in "Idle CPU per profile and a stepped radar contact"
(5.2%) was taken on the profiling binary with the pointer never moved. On the
release binary, pointer parked at (5, 600), the stepped contact alone left
15.6–21.6%: every sweep step still rebuilt most of the full-screen display list
(`RetainedDisplayList::update_inner` 25% of the shell thread), because a
transform change takes the conservative rebuild. Sweep `steps(24)` and contact
`steps(4)` give 6.4% (20 s window). Recording transformed nodes in local space
(the layout-animation stage 4 backlog item) is the real fix.

All 28 profiles, same harness after the redesigns (release, GPU, 20 s idle,
pointer parked): desk 0.7, orbit 0.7, draftboard 0.5, graphite 0.3, halo 0.8,
spool 0.8, sorbet 0.9, tapedeck 1.0, paper 1.1, meridian 1.2, prose 1.2,
bubblegum 1.6, kiln 1.6, pocket 1.6, switchyard 1.6, zenith 1.6, gruvbox-folio
1.8, liquid-glass 2.1, ledger 2.2, amber-crt 2.5, glass 2.8, prism 4.6,
workbench 5.5, material 6.2, nocturne 6.4, cyanotype 6.6, observatory 6.7,
phosphor 21.6 (6.4 after the change above). RSS 244–360 MB over one session.

### 2026-12-13 — Wallpaper picker memory after it closes

Release build, headless Glass at 2880×1800 scale 1, RssAnon. Open the wallpaper
picker, step right eight times, close, wait 8 s (idle reclaim has run).
Baseline: start 176–184 MB, picker open 263–273 MB, closed 246–255 MB, so about
70 MB stays after closing.

- GPU image residency released with the removed surface (shipped; each
  surface's latest scene records the image ids it drew): closed 246.7 MB
  against 249.7, about 3 MB.
- Clearing the CPU image (96 MiB) and raster (48 MiB) caches during idle
  reclaim, which reported 34.6 MB and 12–35 MB cleared: closed 227–239 MB,
  20–22 MB less. Not shipped: a later re-record of an on-screen image would
  miss the cache and paint nothing until its decode publishes.
- `GLIBC_TUNABLES=glibc.malloc.mmap_threshold=1048576` (fixed threshold, two
  pairs): picker open 247/253 MB against 271/273, closed 247/252 against
  253/255. Peak only; not adopted without a CPU measurement.

heaptrack cannot drive this workload: under it every Luau backend exceeds its
sandbox frame-time budget at start, so the wallpaper backend fails and the
picker reports that the folder cannot be read. The remaining ~45 MB is
unattributed.

## 2026-12-13 — Volume drags reach every volume control at once

area: bound service state, Settings audio page

Dragging volume in one place left other volume controls visibly behind. Two
causes:

- **The Settings slider wrote only on release.** Its `<slider>` had
  `onrelease` and no `onchange`, so the bar, control center and OSD kept the
  old value for the whole drag. It now writes on each whole-percent change;
  the shell's 100 ms coalescing (2026-08-15 entry) still paces the backend,
  and the `stateBinding` on `set_volume` publishes each value to every
  observer in the same turn. The sound cue still plays on release.
- **Each throttled drag step published an older value first.** A write parked
  in the throttle window was answered `superseded`, which rolled the bound
  field back to the window's leading-edge value and delivered it to every
  observer before the replacing write published the new value. A superseded
  write now publishes nothing; a later failure still rolls back past it.
  `throttled_drag_publishes_each_step_once_and_rolls_back_past_superseded_writes`
  saw `[50, 55, 50, 60, 50, 65]` before and `[50, 55, 60, 65]` after: one
  delivery per step instead of two.

**Measured.** Release build, `tools/headless-shell` Glass profile at
1920×1080 scale 1, PipeWire state read live and writes blocked by the guard.
A virtual pointer pressed the Settings volume thumb and held four steps of
500 ms each; `grim` captured the bar pill and the Settings label in one
region every 23 ms. Before: neither changed during the 2.0 s drag, and both
changed at release. After: both changed in the same captured frame as each
of the four steps. Dragging the control-center slider already updated the bar
in the same frame before and after. Not yet checked on the live Hyprland
session with real PipeWire writes.

`settings_volume_slider_writes_while_dragging` fails against the old page.
Shell `commands`/`service_state` slice: 49 passed. Frontend `real_surfaces`
settings/glass/audio: 96 passed; `toasts_drop_from_the_top_and_stack_newest_first`
also fails without this change, and
`liquid_glass_launcher_keeps_results_viewport_with_many_apps` passed on rerun.

## 2026-12-14 — EGL loads only the compositor GPU's vendor

`eglQueryDevicesEXT` made libglvnd load and initialize every installed vendor,
so on the hybrid laptop (AMD Phoenix iGPU drives Hyprland, RTX 4060 idle) the
shell opened `/dev/nvidia0` and mapped the NVIDIA driver although every frame
renders on the iGPU. `mesh-shell start` now asks the compositor for its dmabuf
main device over a short-lived Wayland connection before any thread exists and
sets `__EGL_VENDOR_LIBRARY_FILENAMES` to that driver's vendor file (Mesa for
`amdgpu`, NVIDIA's for `nvidia`); a user-set vendor variable wins.

Profiling build, `tools/headless-shell` Glass at 1920×1080 on the AMD render
node, GPU path, sampled 20 s after start, the same binary with glvnd left to load
every vendor (`__EGL_VENDOR_LIBRARY_DIRS` set, which the new code respects) vs
with the restriction, two sessions each: VmRSS 334.1–334.6 → 298.8–299.8 MB
(RssAnon 185.7–186.5 → 175.4–176.9, RssFile 147.6–148.8 → 122.9–123.4), open
NVIDIA device descriptors 5 → 0, NVIDIA library mappings 50 → 0. The discrete GPU
is no longer opened, so it can stay in runtime D3. Headless sessions already set
the variable, so earlier headless numbers did not include this cost; the live
shell did.

## 2026-12-14 — Idle reclaim drops images nothing draws and hidden canvases

Three things kept memory after a surface closed or the shell settled:

- **Hidden surfaces kept their canvas.** A surface hidden after being shown
  kept its scene canvas: node recordings, the images they draw and its GPU
  targets. Hiding now drops the canvas; showing again records into a new one
  (the retained tree and script state stay).
- **The image and raster caches kept every decoded picture.** Idle reclaim
  now removes cache entries whose Skia image has no other owner (no scene,
  recording or upload holds it), so on-screen images keep their pixels and a
  surface that shows again decodes what it needs. Wallpapers prewarmed for a
  never-shown surface are released too.
- **Skia's resource cache kept the wallpaper source's mipmaps** (a third of
  the decoded source, 12.3 MB for 3840×2400) after the source pixels were
  released, because Skia drops entries of a freed image only on its next cache
  access. Idle reclaim purges it after releasing the source.

Profiling build, `tools/headless-shell` Glass, 1920×1080, GPU path, RssAnon
in MiB (KiB/1024), two sessions per binary:

| Workload | Before | After |
| --- | --- | --- |
| Settled (15 s) | 186.5–187.4 | 174.2–177.3 |
| Wallpaper picker open, 8 steps right | 245.3–256.6 | 254.0–255.2 |
| 10 s after the picker closed | 241.8–242.1 | 197.3–199.7 |

The reopened picker had painted all five visible cards 0.4 s after the toggle
in both builds (screenshots). Whole-session check, same harness: open and close
the dashboard, wallpaper picker, radial launcher and Settings, then the debug
inspector: VmRSS settled 311–320 → 299–300 MB, after the four surfaces 374–382
→ 330–341 MB, after the inspector 485–491 → 428–441 MB. Desk and Material
were unchanged within noise (settled 211/225 MB both builds).

## 2026-12-14 — Stylesheet lowering maps rule locations through a line index

`line_column_to_offset` scanned the stylesheet from its first byte for every
rule location it converted, so lowering was quadratic in stylesheet size; it
was 3.7% of shell-process CPU samples during a Glass startup (profiling build,
`perf record -F 1999`, headless). Lowering now builds the stylesheet's line
starts once and looks each location up; other sources (substrings) still scan.

Release test build with LTO off and 16 codegen units, every shipped `.css` file
plus every `<style>` block in shipped `.mesh` files (226 sources, 1,137,770
bytes) parsed and lowered uncached in one process, five alternating rounds on a
loaded machine: scanning 87.8–100.9 ms, indexed 60.7–84.0 ms per pass. In the
startup profile `line_column_to_offset` no longer appears.

## 2026-12-14 — Nocturne's twinkling stars step together

The six twinkling stars in `@mesh/nocturne-sky` run `steps(8)` over 9 s with
delays that fell on five different phases of the 1,125 ms step, so the
full-screen sky repainted about 4.4 times a second and the profile never went
idle in the gallery sweep. The delays are now whole multiples of the step
(stars still twinkle out of phase). Profiling build, headless Nocturne at
1920×1080, GPU, shell CPU over 20 s after a 20 s settle, alternating runs:
4.85–5.40% → 1.95–2.35%.

## 2026-12-14 — radeonsi with ACO instead of LLVM (measured, not shipped)

On the AMD Phoenix iGPU (Mesa 25.2.6) radeonsi compiles Skia's shaders with
LLVM: heaptrack showed about 12 MB of live heap under `ac_compile_module_to_elf`,
`ac_init_llvm_compiler` and the LLVM optimizers, and `libLLVM.so` had 40–60 MB
of pages resident. Profiling build, headless Glass at 1920×1080, GPU, 20 s after
start, the same binary with and without `AMD_DEBUG=useaco`, alternating: VmRSS
299.2–309.1 → 268.2–268.7 MB (RssAnon 177.9–186.0 → 162.1–162.7, RssFile
121.3–123.1 → 106.0). The desktop rendered the same in a screenshot. Not
shipped: setting a driver debug variable for users is a product decision (see
the backlog); the shell could set it in the same pre-thread step that picks the
EGL vendor.

## 2026-12-14 — Profile round trips after the idle-reclaim change

Profiling build, headless at 1920×1080, GPU, start on Desk then switch
Desk → Glass three times, sampling 15 s after each switch, VmRSS/RssAnon MiB,
two sessions per binary. Before this branch: final Desk 360–366 / 240–247.
With idle image release and hidden-canvas drop (merged with main): final Desk
320–323 / 199–203; Glass visits 303–337. Desk starts at 209–214 / 98–104, so
about 110 MB still stays after the first Glass visit; `malloc_info` at Desk
after one Glass visit showed 199 MB of arena memory of which 62 MB was free, so
roughly half is allocator slack and half live data.

Tried and reverted: scheduling an idle reclaim when a profile handoff retires
its components. Final Desk 317–322 / 197–202, the same as without it.

## 2026-12-14 — Phosphor radar steps per keyframe interval

`steps(n)` applies to each keyframe interval, not to the whole animation
(CSS, and `KeyframeAnimation::sample_rule`). The radar sweep has quarter-turn
stops, so `steps(24)` was 96 steps per 12 s revolution (8 repaints a second,
3.75°), and the active contact's `ps-ping 2400ms steps(4)` over two intervals
was 8 changes per cycle (3.3 a second). The "twice a second" in the module
comment and in the 2026-12-13 entries was never true. Sweep `steps(6)` and
ping `steps(2)` give the intended 24 steps per revolution (15°, every 500 ms)
and four ping states per cycle.

Release build, headless sway, GPU path, 1920×1080, pointer parked at (5, 600),
10 s settle, three fresh sessions per variant, three 20 s windows each:
before 5.0–5.4% CPU, after 2.3–2.6%. Both animations removed: 1.2% (one
session), so the radar now costs about 1.3 points instead of 3.9. Switching
Desk → Phosphor until `headless-shell wait-idle` passes: before 13–16 s,
after 4 s (three sessions each). The main thread wakes about 16 times a second
for about 3.7 painted frames.

Per-step cost is unchanged: a profiling-build perf capture (15 s) put most of
the main thread in full-tree passes a transform or opacity change forces
(`collect_display_entries` with no sparse patch, `node_eligibility`, restyle,
`normalize_accessibility_dirty`), about 3.5 ms CPU per frame across threads.
Recording transformed nodes in local space (layout-animation stage 4) remains
the fix for that.

## 2026-12-14 — Clock ticks keep Taffy geometry when a button label changes

Each Glass bar clock tick writes the seconds text and the `title`/`aria-label`
of the button around it. The retained text-patch check accepted only text
leaves in the dirty set, so the button sent every tick through Taffy
(`layout_producer` 1,095 visits over the bar). An element that is not measured
and whose Taffy style is unchanged now brings no new layout input; text leaves
still compare every intrinsic probe.

Release test binary, `probe_glass_bar_clock_tick` (temporary probe: glass-bar
at 1920×100 into a scene canvas, startup animations finished, waits for each
real one-second tick, script through scene recording), CPU 6, the same binary
with the old check behind an environment switch, four alternating pairs of 12
ticks: p50 1.413–1.570 → 1.286–1.479 ms. With profiling on, the Layout stage
went 410 → 104 µs and `layout_producer` 1,095 → 0. The test
`stable_text_patches_preserve_geometry_beside_non_layout_attribute_changes`
checks zero producer visits and full-layout parity, and that a changed button
width still lays out. Small in absolute terms: the tick's remaining ~1 ms is
spread across script (~0.3 ms), scene recording of the pill's eight nodes and
display-list repair, with no single pass dominating.

## 2026-12-14 — Modules without settings share one settings schema

`register_graph_settings_schemas` gave every installed module (225 in the
checkout) its own JSON copy of the module namespace fields, so the settings
store held ~4.7 MB of identical schema documents. A namespace schema is now an
`Arc<serde_json::Value>`, and every module without contributed settings shares
one document; modules with props still get their own merged copy.

Profiling build, `tools/headless-shell` Desk at 1920×1080, GPU, gperftools heap
profile (`LD_PRELOAD=libtcmalloc.so`, `HEAPPROFILESIGNAL`) dumped 30 s after the
shell went idle, one session per binary (the count is deterministic): live
bytes under `register_graph_settings_schemas` 4.79 → 0.20 MB, whole live heap
76.7 → 73.0 MB. Config (67) and shell lib (508) tests pass.

## 2026-12-14 — What a Glass visit leaves behind, and idle release of effect rasters

**Where the round-trip memory goes.** heaptrack could not run a profile switch
(its global lock spun the shell at 145% CPU for ten minutes without finishing
startup), so the shell ran under gperftools' heap profiler instead
(`LD_PRELOAD=libtcmalloc.so HEAPPROFILE=… HEAPPROFILESIGNAL=12`, sandbox frame
budget raised by a local-only patch so backends start under it), dumping after
`wait-idle` plus 30 s at each step of Desk → Glass → Desk → Glass → Desk.
Live heap: Desk 76.4 MB, Glass 152.2, Desk 97.2, Glass 152.9, Desk 98.3. So
nothing leaks per trip; the first visit leaves about 21 MB live, and the rest of
the ~70 MB RssAnon growth is glibc keeping freed memory it cannot return. The
21 MB, by allocation site: box-shadow rasters still in the 32 MiB
`SHADOW_RASTER_CACHE` 7.2 MB, rounded-gradient rasters 2.2 MB, Luau objects
3.2 MB, Glass modules' compiled catalog entries and parse cache 2.4 MB, the
previous theme revision's shared component defaults 2.2 MB, glyph pages
filled by Glass text 3 MB.

**Change.** Idle reclaim (already scheduled after profile switches and
visibility changes) now also runs on the painting thread before its worker
trims the heap: shadow, rounded-gradient, glass lens-tile and rim rasters whose
Skia image has no other owner are dropped (a later CPU paint rasterizes them
again; recorded scenes keep theirs), and the shared theme value and component
default caches keep only their most recent theme revision.

Profiling build, `tools/headless-shell` at 1920×1080, GPU, start on Desk, then
Glass, Desk, Glass, Desk, sampling 20 s after each switch, two sessions per
binary (the after binary also has the shared settings schema, which accounts
for the ~5 MB at Desk start), RssAnon MiB:

| Step | Before | After |
| --- | --- | --- |
| Desk start | 102.9–104.7 | 98.2–98.5 |
| Glass | 178.9–188.9 | 179.3–182.6 |
| Desk after one trip | 168.8–181.5 | 162.9–163.0 |
| Desk after two trips | 185.0–194.5 | 172.2–173.6 |

VmRSS after two trips 305.6–315.0 → 292.7–294.1 MiB. Render (480), elements
(380) and shell lib (508) tests pass; `idle_release_drops_only_effect_rasters_nothing_else_holds`
checks that a raster still drawn elsewhere stays cached.

Remaining: ~60 MB of allocator retention after the first trip. Glass's
component and Luau allocations interleave with long-lived ones made during its
session, so whole pages rarely free; `malloc_trim` already runs. Candidates are
building a retiring profile's replacement before (not while) the old one is
alive, or giving the shared Luau realm its own allocator region.

## 2026-12-14 — Moved nodes replay their scene recordings (layout-animation stage 4, part)

A layout animation gives every moved node a new display payload, so the scene
node cache recorded each one again every frame. The cache now keys a recording
by device size and clip relative to the node's own origin and replays a node
whose payload differs only in position under the whole-pixel translation
(`paints_like_translated` in `prepared_scene/node_cache.rs`). Nodes that read
their surface position (affine paint, scroll content, backdrops, materials,
filters, render sources) still record. Separately, painted-rect samples are
marked PAINT only: they skip accessibility normalization and keep their
retained style/attribute/state fingerprints.

Release test binary (`lto = "thin"`, one codegen unit),
`layout_animation_profile` (new; 40 keyed rows under a header whose height
toggles 20 ↔ 120 px, 400×900 scene canvas, six toggles, 135–139 animation
frames per run), CPU 6, three sequential runs each, machine shared with other
builds (load average ~17), recording change only (the PAINT-only marking was
not timed in release):

| | before | after |
| --- | --- | --- |
| frame wall mean | 2.87–3.32 ms | 2.94–3.08 ms |
| nodes recorded / reused per frame | 107.3 / 0 | 12.6 / 94.7 (92.7 translated) |
| `paint_traversal` per frame | 1.49–1.70 ms | 0.95–1.00 ms |
| `paint` per frame | 0.93–1.10 ms | 0.66–0.68 ms |
| `render_object_sync` | 0.26–0.28 ms | 0.30–0.31 ms |
| `retained_display_list_update` | 0.58–0.65 ms | 0.68–0.72 ms |

The recording stages drop by about 0.8 ms per frame, but the frame's wall time
did not move measurably in these runs; four alternating pairs taken under
heavier load (average 21) gave 6.05–7.20 ms before and 4.49–5.99 ms after,
too noisy to quote. The profile now also reports thread CPU time from
`/proc/thread-self/schedstat`; rerun it on a quiet machine before claiming a
frame-time win. With the PAINT-only marking, moving frames visit
`accessibility_project` 0 times (123 before; asserted by
`painted_rect_frames_skip_semantic_projection`). A flat perf profile of the
recording-only build put the remaining cost in `RetainedDisplayList::update_inner`
(every moved node is a dirty display entry, past the sparse-patch threshold),
retained-fingerprint hashing (now skipped for painted-only nodes),
`FrameSnapshot` capture and per-sample `lifecycle_node_by_id_mut` lookups.

## 2026-12-15 — Effect read observation of table globals: measured, then made cheap

`a47a1dd7` · area: scripting effects

03524d51 moved every table global out of `_ENV` and back around each effect
run, one mlua call per name that re-created the name string, and sent every
read of a moved global through the Rust `__index` callback for the whole run.
The names are now a cached Lua array moved in one raw-stack pass into a
separate observed table; the first read or assignment of a name puts it back in
`_ENV`, so later reads are raw, and one `lua_next` pass returns the rest. Which
effects re-run is unchanged.

Builds: HEAD; HEAD with only the observation call disabled (the pre-03524d51
effect path, isolated from 54 later commits); HEAD plus the fix. Release,
alternating runs, shared machine at load average 9–34.

New ignored `compound_global_effect_run_profile`: one effect, 32 small table
globals and 16 functions, 2,000 forced re-runs per sample, 25 samples per
build. Reads one number: 152.4–225.4 µs/run (median 160.6) with observation,
75.1–91.8 (78.2) without, 80.0–210.9 (84.5, one outlier) fixed. Reads a table
global 300×: 252.3–296.1 (265.3), 84.5–98.0 (87.5), 90.6–101.8 (94.6).

End to end the difference is inside noise in all three builds.
`launcher_typing_profile` (glass-dock, 300 apps, "applic 21",
`MESH_TYPING_ROUNDS=6`, median keystroke, 8 runs): 1.93–3.85 / 1.81–2.30 /
1.87–2.37 ms. `glass_service_delivery_profile` (shipped Glass, shell-thread
CPU, median of 5 rounds, 6 runs): visualizer 137.7–256.8 / 135.8–263.8 /
139.7–274.2 µs per update; apps 1062.8–1867.1 / 1079.3–1873.8 / 1174.6–1854.8.

Merged main: scripting lib 508 passed, 1 known failure.

## 2026-12-15 — `scroll-fade` on Settings disables the scroll shift: reverted

Release, `d9_settings_scroll_frame_gate` (shipped Settings, 60 touchpad frames
plus momentum to offset 276, CPU raster), 5 runs each. Before (3f353712):
p50 1.13–1.41 ms, p90 1.39–1.90 ms, 59/60 finger frames shifted. With
`scroll-fade: 28px` on `.settings-scroll` and `20px` on `.sidebar-scroll`
(c4c4b6fe): p50 8.94–9.44 ms, p90 10.13–10.80 ms, 0/60 shifted. The masked
scroll repaints the whole viewport each frame. Settings' use was reverted;
the mask feature stays. Next: shift retained content and repaint only the
fade bands.

## 2026-12-16 — Masked scrolls shift pixels; Settings scroll-fade restored

`b9b90fd2`, `12350526` · area: scroll shift, mask-image/scroll-fade

A scroll element that composites as its own group (opacity, `scroll-fade`, or a
horizontal/vertical `mask-image` whose opaque part is one span) now plans the
in-place pixel shift. The mask's partial bands across the motion are anchored,
and a `scroll-fade` band covers the fade length before and after the scroll;
the anchored-copy damage replays the rows the old band pixels moved into.
Horizontal and vertical masks draw as a precomputed alpha strip sampled at
pixel centres (the Skia gradient was relative to the repaint region, so a band
repainted alone was one colour level off a full paint at 1.25×). Angled or
split masks keep the viewport repaint; a non-solid backdrop under the viewport
still falls back to full repaint as before.

`d9_settings_scroll_frame_gate` (release, 920×900 Appearance page, 60 finger +
30 momentum frames): fade before the fix p50 8.94–9.44 ms, 0/60 shifted (5
runs); after p50 1.49–2.06 ms, p90 1.84–3.17 ms, 59/60 shifted (8 runs); no
fade, same build, p50 1.42–1.55 ms, 59/60 (5 runs). Host load average 6–19.
Parity: `scrolling_inside_a_masked_scroll_matches_a_full_paint` (19 offsets × 3
scales) and `settings_scroll_repaints_match_full_paint` with the fade. Merged
main: render lib 511 passed; frontend-runtime 863 / 17, all baseline.

## 2026-12-16 — Icon-pack fonts are mapped instead of copied

`e9563500` · area: resources, icons. Icon-pack preparation read each pack font
into a Vec and copied it into an `Arc<[u8]>` kept for the session; the
15,073,268-byte Material Symbols font was the largest live-heap site at Desk
(14.7 of 73.1 MB, gperftools heap profile, all backends, locally raised frame
budget) with a 30 MB transient on every preparation. Pack fonts are now private
read-only mappings (`SharedBytes`, contained no-follow open); re-preparing an
unchanged file keeps the mapping; 0.7–0.8 MiB of it is resident.

Profiling build, `tools/headless-shell` 1920×1080, GPU, Glass → Desk → Glass →
Desk, 20 s after wait-idle, 4 before / 3 after sessions, MiB:

| Step | VmRSS before | after | RssAnon before | after |
| --- | --- | --- | --- | --- |
| Glass settled | 302.5–311.5 | 288.2–289.1 | 183.2–192.5 | 167.6–168.7 |
| Desk | 290.8–311.7 | 272.1–276.0 | 170.7–192.1 | 150.7–154.6 |
| Glass again | 331.2–346.8 | 317.4–321.0 | 210.5–226.3 | 195.1–198.7 |
| Desk after round trip | 302.3–327.0 | 290.0–292.5 | 182.2–207.4 | 168.6–171.7 |

RssFile +1.2 MiB. Remaining heap at Desk: Luau 14.9 MB (backends 11.8),
compiled catalog 7.1 (parse-memo duplicate ASTs 3.9), glyph pages 5.1, Mesa
shader compile and dmabuf ~9, module discovery and graph 8.3. RssFile: libLLVM
57.6 MiB (Pss 8.2), mesh-shell text 37.8 MiB private, libgallium 14.7. Idle
Glass ~8% CPU in headless sway, 22% of samples in polling helper processes
(`pgrep`, `wpctl`, `hyprctl`). Shell lib 518, render lib 511, frontend 118+3.

## 2026-12-16 — Shared parsed components, lazily grown glyph pages, boxed module manifests

area: frontend compiler, render text/image pages, module graph. The component
parse memo, the compiler's own parse cache and the compiled catalog each held a
full copy of every parsed component, plus one per import alias. The memo now
hands out `Arc<ComponentFile>` (`parse_component_shared`), compiled modules keep
that allocation, and the compiler's duplicate cache is removed; a style with
`url(` still gets its own absolutized copy. Glyph and image pages allocated all
1024 rows from their first cell (a 4 MiB color page at Desk for icons); they now
start at 64 rows and double. The installed graph's nodes and the shell's module
instances hold their manifests behind `Arc`, so their tables no longer reserve
several KiB per bucket.

Profiling build, `tools/headless-shell` 1920×1080, GPU, Glass → Desk → Glass →
Desk, 20 s after wait-idle, 5 sessions per build alternating builds, base main
67e6020d, frame budget raised locally in all builds. RssAnon / VmRSS MiB:

| Step | before | parse sharing + pages | + boxed manifests |
| --- | --- | --- | --- |
| Glass settled | 170.4–172.2 / 291.0–292.6 | 162.7–166.8 / 283.2–287.4 | 162.3–168.0 / 282.7–288.7 |
| Desk | 155.2–160.0 / 276.4–281.3 | 142.0–147.6 / 263.2–268.8 | 140.8–146.7 / 262.0–267.9 |
| Glass again | 201.6–207.1 / 323.7–329.2 | 187.5–189.4 / 309.7–311.5 | 183.4–190.0 / 305.6–312.2 |
| Desk after round trip | 174.2–178.9 / 295.4–300.0 | 156.5–159.0 / 277.8–280.1 | 157.0–160.1 / 278.2–281.4 |

gperftools live heap (one session per build; Desk start / Glass / Desk after
trip): 60.34 / 152.40 / 77.20 → 53.42 / 144.17 / 68.80 → 51.72 / 142.51 / 68.05
MB. Catalog compile 7.46 / 11.84 / 10.76 → 4.14 / 6.79 / 6.59; glyph pages
5.25 / 5.41 / 5.35 → 0.33 / 0.71 / 0.43; graph module table 1.02 → 0.07, shell
module-instance table 0.59 → <0.07. The boxed manifests are inside RSS noise.

Evaluated, not changed: backend Luau VMs (17 at Desk). Luau's per-VM size-class
pages hold ~15 MB and loaded chunks ~6.3 MB; shared bytecode would not reduce
the per-VM function objects, backends run on separate threads so they cannot
share a VM, and GC pacing is already tuned. mlua 0.11.6 installs its default
`require` in every VM (1.15 MB total); removing it needs an mlua change.

Tests: component 135, frontend 119, module 394, render 512, shell lib 518, lsp
and cli pass; frontend-runtime 867 / 18 failing, all baseline plus the
intermittent observatory showcase test, which also fails on main.

## 2026-12-16 — Module-scoped component style rules

Every rule in a surface's restyle set now carries an interned module scope
(`ModuleScope`, compared by pointer); before, only imported modules' rules did,
and they compared module-id strings. Candidate lookup is unchanged: the index
still keys rules by class, tag, id or state, and the scope check rejects other
modules' rules first.

Release, `glass_dock_hover_animation_profile` (60 frames, 16 ms pacing), three
processes per side, HEAD `bbb4aff5` vs this change: run mean 1.880–2.333 →
2.271–2.307 ms, p50 1.717–1.947 → 1.842–1.845 ms, `style_restyle` per frame
0.030–0.037 → 0.035–0.037 ms. Within noise. This workload restyles few nodes;
there is no full-surface restyle gate. `navigation_hover_profile` no longer
runs: it asserts four popover triggers and the navigation bar now has five
(brightness), so it fails on HEAD as well.

## 2026-12-16 — Hyprland providers stop polling outside Hyprland; audio-device retries back off

area: backend providers (Luau). `hyprctl` cannot reach a compositor without
`HYPRLAND_INSTANCE_SIGNATURE` (its own error: "can't send: no
HYPRLAND_INSTANCE_SIGNATURE"), yet outside Hyprland `hyprland-display` kept its
3 s poll with two `hyprctl` launches per tick while its interface had
consumers (both profiles), and `hyprland-apps` retried `hyprctl clients` every 1–30 s forever.
`hyprland-display`, `hyprland-input`, `hyprland-apps`, `hyprland-wm` and
`hyprland-surface-geometry` now read the signature once in `start`; without it
they report unavailable, set the poll interval to 0 and start no `hyprctl`
(`hyprland-wm` still follows ext-workspace records, and no longer falls back to
`hyprctl activewindow` without an instance, which would have run every 500 ms
under a compositor that offers ext-workspace). `wpctl-audio-devices` without
PipeWire re-subscribed and ran a failing `wpctl status` every 3 s; its retries
now double from 3 s to 60 s until a read succeeds. `wf-recorder`'s check for a
recorder started outside MESH runs `pgrep` every 30 s instead of 10 s. In a
Hyprland session nothing else changes: the providers keep their event sockets,
safety polls and command paths.

Release build (same binary before and after; only Luau changed), base
70565ffb, `tools/headless-shell` 1920×1080 headless sway (no Hyprland,
PipeWire, UPower or NetworkManager; the session's `hyprctl` guard blocks every
call and runs `bash` + `date`), each session 30 s after wait-idle, then 60 s.
CPU is `/proc/<pid>/stat` utime+stime of mesh-shell plus reaped children
(cutime+cstime), 3 sessions per profile; exec counts are successful `execve`
calls under `strace -f --seccomp-bpf`, one separate session per profile.

| Profile | CPU total before | after | children before | after | execs/min before | after |
| --- | --- | --- | --- | --- | --- | --- |
| Glass | 8.30–10.86% | 6.33–9.23% | 1.87–2.93% | 0.35–0.57% | 254 | 29 |
| Desk | 1.95–2.53% | 0.18–0.90% | 1.50–1.98% | 0.10–0.13% | 215 | 15 |

Glass's own-thread CPU (6–9%) is the shell's frame work and varies with host
load from a parallel build; the reaped-children share is the measured effect.
Before, 39 of Glass's 48 helper launches per minute were `hyprland-display`
(`hyprctl monitors -j`, `hyprctl hyprsunset temperature`), plus 6 `pgrep` and
4 `hyprctl clients`; after, 2 `pgrep`, 2 `df` (proc-system), 2 `wpctl`
(pipewire-audio's 30 s unavailable poll), the `hyprland-keybinds` 60 s re-read
(`sh` + 3 `cat`), `brightnessctl`, `playerctl` and the wallpaper listing
remain. In Hyprland the idle spawns were already event-driven except that
`pgrep` (now 2/min instead of 6) and the 60 s hyprsunset read; the rest is
backlogged.

## 2026-12-16 — Startup and profile-switch phase timeline

The shell now logs `mesh_timeline` lines: startup phases measured from process
start (read from `/proc/self/stat`, held until `run` so CLI queries log
nothing), each surface's first paint, "all N visible surfaces painted" and
"hidden surfaces prewarmed"; a profile switch logs candidate graph, resources,
catalog, mounts, candidate backends, commit, incoming paint and retirement.

Baseline (HEAD `0105e97d` plus the timeline only). Profiling build with
`CARGO_PROFILE_PROFILING_LTO=false CARGO_PROFILE_PROFILING_CODEGEN_UNITS=16`,
`tools/headless-shell` on sway headless, one 1920×1080 output, cold
`restart <profile>`; the machine was shared with another lane's compiles, so
ranges are wide. Exec → all visible surfaces painted, 5 runs each: glass
1447–1925 ms, desk 3315–3736 ms, material 3040–3440 ms.

Glass phases (typical run): `Shell::new` ~300 ms (authoring snapshot load for
the profile 100–150, wallpaper decode 82–90), discovery ~150 (the same graph
loaded again), theme 36, resolve ~135 (resource explanation snapshot), frontend
load ~100, mount 280–415 (Settings alone 206, of which 115 declared-icon
diagnostics), theme service sync 173–218 (`theme_coverage` parsing all 40
themes' CSS, 567 KB), first paint 145–200. Desk and material add ~1.5 s in
resolve (the resource explanation resolves every declared icon through cold
XDG theme lookups on the shell thread) and ~1.2 s in mount (declared-icon
diagnostics, same lookups).

Switches, 5 rounds: glass→desk committed 2893–5467 ms, previous retired
3340–6166 ms; desk→glass committed 1191–9369 ms (one outlier waited 8.2 s for
candidate backends), retired 1701–10235 ms. Desk resources prepared 1.65 s
(1.1 s resource explanation icon lookups); desk commit ~1.2 s (686 ms declared
missing-icon diagnostics). Glass: backends ready 380–500 ms after start, commit
300–900 ms.

## 2026-12-16 — Declared-icon checks and resource explanations leave startup and switch paths

Two consumers resolved every declared icon through cold XDG theme lookups on
the shell thread before the first frame: mount-time `missing_required_icon` /
`missing_optional_icon` diagnostics, and the resource explanation built with
each prepared resource snapshot. Mounting now hands the shell a
`DeclaredIconCheck` (lock-free `ModuleIconLookup` resolution plus the
component's `Diagnostics` handle); the shell runs all of them on one
`mesh-mount-check` thread once every visible surface has painted (and, during
a switch, once the incoming surfaces have). The explanation keeps its base
snapshot and a private icon registry and resolves icons on first request (or
on a background thread when debugging is enabled).

Same build and harness as the timeline entry. Desk startup, exec → all visible
painted: 3315–3736 ms → 1009–1012 ms (2 runs at the intermediate step); the
resolve phase fell from ~1.5 s to ~40 ms and mount from ~1.2 s to ~150 ms.
Switch glass→desk committed 2893–5467 → 423–884 ms; desk→glass committed
1191–9369 → 1137–1811 ms (3 rounds; the remaining glass time is waiting for
its candidate backends).

Where the deferred checks start, glass startup, 3 interleaved runs each on the
final tree, exec → all visible painted: checks run inline at mount (the old
placement) 1103–1321 ms; a thread spawned at mount 1188–1232 ms (2 quiet runs
of 4); after first paint 1040–1114 ms. A thread spawned at mount competes with
the first frames' icon and glyph jobs on the resource worker, so the checks
wait for the first paint.

## 2026-12-16 — Theme coverage parsed once per source, in parallel

`full_theme_service_payload` reports `theme_coverage` for every installed
theme, and each coverage parsed that theme's stylesheets with lightningcss
(40 themes, 567 KB of CSS) on the shell thread, at startup, on every theme
service publication and again for graph diagnostics. `theme_module_targets`
now memoizes successful summaries by source text (process-wide, 128 entries),
and the payload computes all coverages with rayon before building entries.

Same build and harness. perf at 999 Hz over a glass startup: shell-thread
samples under `full_theme_service_payload` 404 → 66. The "theme service
synced" phase 173–218 ms → 150–163 ms (the rest is payload assembly and the
other service syncs). Exec → all visible painted, glass, interleaved with the
previous step: 1481–1767 → 1402–1760 ms, within this machine's noise.

## 2026-12-16 — Startup loads the graph once; parallel graph indexing and wallpaper decode

Resolving a profile with `from` loaded an authoring snapshot for the profile,
and discovery then loaded the same graph again. Startup now keeps the graph
(`startup_composition_with_graph`, same `load_authoring_snapshot` discovery
used) and discovery takes it when nothing is committed yet. Graph assembly
computes module source digests and each surface module's `<props>` schema
(entrypoint parse) with rayon before the serial passes. The wallpaper the
refraction backdrop samples decodes on `mesh-backdrop-load` while the graph
loads; the first render and a theme reload join it first.

Same build and harness. Glass `Shell::new` (exec → run) ~300 ms → 150–195 ms
and discovery ~150 ms → ~45 ms.

Cumulative, HEAD `0105e97d` plus the timeline vs this change, interleaved
base/final, 5 cold `restart <profile>` runs each, exec → all visible painted
(→ hidden surfaces prewarmed):

| profile | before | after |
| --- | --- | --- |
| glass | 1412–1712 ms (2586–2994) | 979–1275 ms (1880–2092) |
| desk | 3319–3600 ms (4370–4629) | 771–1049 ms (1706–1839) |
| material | 3043–3418 ms (3962–4350) | 831–1213 ms (1649–2010) |

Profile switches, 5 rounds of glass→desk→glass from a glass start, switch
request → committed (→ previous profile retired):

| switch | before | after |
| --- | --- | --- |
| → desk | 2971–3262 ms (3441–3726) | 441–692 ms (908–1216) |
| → glass | 1247–1685 ms (1755–2186) | 1118–1356 ms (1632–1902) |

What remains in the glass switch is its candidate backends: resources are
prepared after 270–305 ms and the backends report ready 520–560 ms later in
both builds. Startup's largest remaining phase is the first paint itself:
430–580 ms from "core running" to the last visible surface, CPU-bound tree
building and paint on the shell thread (perf: 94% under the components'
`paint`, of which 44% `build_tree_with_surface_css_props_inner`) while the
resource worker resolves the frames' cold XDG icon lookups.

Tests: module 394, theme 64, shell-adapter 10 pass; shell lib 523 / 1 failing
(`settings_scroll_frames_through_the_shell_stay_paint_only`, which fails the
same way on `0105e97d`); frontend-runtime 871 / 18 failing, all in the known
baseline list.

## 2026-12-16 — Switch candidates start at request; GPU worker starts at connect

**Profile switch.** Candidate providers used to start only after the
candidate's resources were prepared, its catalog compiled and its frontends
mounted, and the switch then waited for every one of them. They now start when
the switch is requested (`launch_profile_candidates`, before the resource job
is polled), so `start(self)` runs in parallel with resource preparation,
catalog compilation and mounting. The commit happens when every candidate is
ready, or `CANDIDATE_READY_WAIT` (250 ms) after they started. A provider still
starting at that point is adopted: it serves contract defaults until its first
snapshot, and its later readiness or failure goes through the active runtime's
supervision. Readiness handlers commit only when every candidate is ready; the
deadline is checked once per loop turn, after that turn's messages are drained,
so a batch that arrives at the same time is counted before adoption. Cancelling
or rejecting a switch during resource preparation stops the candidates it
started. The candidate's wallpaper also decodes on `mesh-backdrop-load` from
the request instead of synchronously inside the commit (`apply_backdrop_settings`
cost ~155 ms of the commit for Glass's `silk-folds.jpeg`; it is now ~3 ms).

Two defects found while measuring this, both fixed before the numbers below:
a readiness message that committed mid-batch let the rest of the batch arrive
after the retag and be dropped; and an adopted provider that had not yet
reported inherited its predecessor's `Stopped` status (same module id, identity
retagged at commit), which made every later message from it be ignored as
coming from an inactive identity. Adoption now drops a status entry whose
identity is not the adopted incarnation's.

Per-provider ready time after start (HEAD build, 6 desk→glass switches,
profiling build, headless sway 1920×1080): systemd-session and
networkmanager-network 14–54 ms, hyprland-surface-geometry 30–76, cava-visualizer
22–87, hyprland-keybinds 43–93, wf-recorder 55–90, proc-system 45–151,
hyprland-config 68–148, mpris-media 137–243, open-meteo-weather 397–415 (two
serial HTTP requests in `start`). Weather alone set the old wait.

Switch to Glass, request → committed (→ incoming surfaces painted → previous
profile retired), HEAD `0f34603a` vs this change, profiling build (LTO off, 16
codegen units), headless sway, 6 glass→desk→glass rounds each, alternating
builds in blocks of 3:

| | committed | incoming painted | previous retired |
| --- | --- | --- | --- |
| before | 844–1264 ms (median 990) | 1047–1599 (1214) | 1362–1923 (1540) |
| after | 618–910 ms (median 681) | 819–1231 (892) | 1135–1569 (1216) |

After the change the candidates start at 168–257 ms and frontends are mounted
at 349–560 ms; by then the 250 ms wait has usually elapsed, so the commit
adopts whatever has reported (9 of 10 in 3 rounds, 0 of 10 in 3 when mounting
held the shell thread past the providers' first reports). The commit itself is
still 170–210 ms, mostly the theme publish (59–77 ms) and service seeding; the
candidate graph load (`load_authoring_snapshot_for_profile`, 100–150 ms on the
shell thread) is the largest phase before it.

**First paint.** All five visible Glass surfaces paint in one turn. Under
strace the shell thread waited ~275 ms on `mesh-scene-render` during that turn:
`SceneRenderThread::spawn` blocks on EGL initialization and a probe on the
first canvas request. `GpuPresenter::prestart` now spawns that initialization
on `mesh-gpu-start` as soon as the dmabuf feedback roundtrip completes, and the
first canvas request joins it. Glass startup, `startup: core running` → all
visible surfaces painted, 6 cold `restart glass` runs each, interleaved:
before 377–575 ms (one outlier at 1192 excluded), after 301–434 ms. The bar
remains the dominant surface: `component.paint` 123–192 ms wall for 74–111 ms
thread CPU. `/proc/thread-self/schedstat` shows <2 ms of run-queue delay,
`getrusage` no major faults and ~13k minor faults, and the off-CPU remainder is
futex waits on `mesh-helper-spawn` (backend `mesh.exec` forks: each `clone`
takes ~10 ms under strace and holds the process mm) and `mesh-render-res`.
Disabling `PR_SET_PDEATHSIG` did not change it (144–158 vs 149–173 ms), and a
64 MiB `M_TOP_PAD` with a 256 MiB trim threshold gave 123–172 vs 150–162 ms,
within noise.

Rejected (measured, reverted):

- Compiling every local component's Luau bytecode on rayon at mount so the
  first paint loads cached bytecode: glass-bar `component.paint` 161–192 ms vs
  135–186 ms without; the first paint does not wait on compilation enough for
  the parallel work to show through the shell thread's other costs.
- Default malloc arenas instead of the two-arena cap: bar paint 145–180 vs
  135–175 ms, 3 alternating runs each.

Tests: shell lib 525 pass (the `settings_scroll_frames_through_the_shell_stay_paint_only`
failure seen on `0105e97d` no longer reproduces); module 399, presentation 125
(128 with `gpu`), render 512 plus its integration tests pass; frontend-runtime
871 / 18 failing, all in the known baseline list. No new test covers the
deadline adoption path: shell tests suppress backends, and it was checked in
the headless harness (no ignored messages from adopted providers after the two
fixes above; services populated in a screenshot after the switch).

## 2026-12-16 — Input-to-commit latency: popups present on configure, accessibility walks once

**Tracer.** `MESH_INPUT_LATENCY=1` (commit `57913311`) logs each press, scroll,
motion and key press with the profiling stages that follow it and every
surface's first commit with its `wp_presentation` verdict
([guide](../../docs/performance-profiling.md#input-to-commit-latency)). All
numbers below are click (or scroll) → first commit of the opened surface, and
→ presented.

**What a popup open cost.** A warm Glass dock-launcher open (one sample,
before) took 104 ms to commit: press frame 11.7 ms after waiting for the dock's
frame callback; the creation frame 33 ms; the popup painted (7.2 ms) before its
first configure arrived, so the present returned `NotReady`; that requested a
parent repaint, which waited for the dock's next frame callback, rendered the
shared tree again (21.8 ms) and repainted the popup (6.5 ms) before it
committed. Desk's launcher and Glass's calendar showed the same pattern. In
`perf` (12 Desk launcher opens) `normalize_accessibility_dirty` and
`capture_dirty_split` were 25% and 7% of `paint_pass`: both walked from the
root for every affected index, recomputing `NodeEligibility` along the way
(O(N·depth) over the entering popover subtree).

**Changes.**

1. A child popup whose present returns `NotReady` keeps its painted canvas and
   is flagged `present_deferred`; each render turn presents flagged popups that
   are configured and unblocked without painting anything
   (`present_deferred_child_frames`). The parent is no longer repainted.
2. A parent with an entering popover whose popup is not yet created ignores its
   own frame callback (buffer release and in-flight GPU scenes still gate it),
   so the creation frame follows the press frame directly.
3. `FrameSnapshot` resolves live eligibility once per affected index from its
   parent's (`live_policies`, preorder) and only walks paths to fetch nodes.
   Afterwards the two functions are 12% and 4.5% of `paint_pass`; the old
   `live_node` (51% of the accessibility pass) is gone.

**Measurement.** Profiling build (release + debuginfo), headless sway
1920×1080 scale 1, GPU path, on a machine shared with other agents' builds
(load 8–12). Two sessions ran at once, base (`57913311`, tracer only) and new,
and every open alternated between them: 3 cold opens (first after restart)
and 10 warm per popup and build. Median [range], ms; "AB" is an earlier paired
run of changes 1–2 alone (warm medians, presented).

| popup | | base commit | new commit | base presented | new presented | AB presented |
| --- | --- | --- | --- | --- | --- | --- |
| Glass dock launcher | warm | 51.3 [26.6–79.0] | 18.4 [13.6–31.2] | 68.0 [43.3–93.6] | 21.3 [19.5–37.2] | 65.8 → 30.2 |
| | cold | 54.6 [44.7–62.8] | 17.1 [16.4–32.4] | 63.9 [54.9–71.3] | 20.2 [20.0–40.0] | |
| Glass calendar | warm | 103.1 [42.6–175.3] | 64.1 [43.5–125.6] | 119.6 [59.4–180.1] | 72.7 [44.6–130.3] | 69.6 → 44.8 |
| | cold | 50.5 [42.0–74.2] | 36.1 [36.0–36.2] | 58.5 [57.6–76.7] | 44.2 [39.6–45.0] | |
| Glass control center | warm | 34.5 [17.8–42.3] | 29.4 [9.9–35.0] | 50.9 [24.8–58.8] | 30.9 [21.3–36.6] | 53.1 → 29.7 |
| Glass dashboard (layer) | warm | 14.6 [10.0–27.5] | 19.4 [10.3–34.1] | 19.2 [18.5–44.8] | 31.2 [15.4–51.1] | 19.1 → 22.5 |
| Glass radial (layer) | warm | 6.8 [5.5–16.1] | 9.5 [5.8–23.3] | 18.9 [14.2–33.2] | 19.2 [11.2–37.0] | 36.0 → 28.1 |
| Glass Settings window | warm | 14.1 [9.7–24.4] | 12.4 [11.1–15.8] | 18.7 [11.9–35.6] | 18.5 [18.2–28.5] | 18.8 → 18.7 |
| | cold | 61.9 [53.4–72.4] | 59.8 [54.0–82.1] | 63.0 [62.7–73.4] | 63.7 [60.8–83.4] | |
| Desk launcher | warm | 37.0 [31.4–45.8] | 30.2 [22.1–34.1] | 53.7 [48.1–62.8] | 30.8 [22.8–34.8] | 117.8 → 72.3 |
| | cold | 66.4 [45.9–81.7] | 37.2 [34.6–42.6] | 82.8 [62.2–97.8] | 38.0 [35.5–43.3] | |
| Desk profile switcher | warm | 16.6 [14.4–20.2] | 14.0 [11.4–18.2] | 22.4 [21.7–23.8] | 22.7 [21.9–23.5] | 22.7 → 23.0 |
| Desk Settings window | warm | 32.1 [16.9–75.6] | 30.5 [12.7–53.3] | 42.7 [20.3–77.9] | 48.4 [20.1–62.3] | 20.6 → 20.6 |
| | cold | 100.1 [69.8–137.8] | 67.2 [65.8–80.9] | 106.9 [70.7–140.4] | 78.3 [74.4–82.5] | |

Renders before the commit dropped by one for every promoted popup (Glass dock
launcher 5 → 3–4, calendar and control center 5 → 4, Desk launcher and switcher
5 → 4). The dashboard and radial are layer surfaces the changes do not touch;
the dashboard's own render CPU per open is unchanged (168 ms summed over the
2 s window either way) and the difference is within its spread. The switcher
was already presented on the vblank after its commit, so committing earlier
does not move its presented time.

Scroll and hover (input → first commit of the surface under the pointer,
2 paired runs, 12–32 samples each, p50 commit / presented): Glass Settings
scroll 10.4 / 11.6 and 6.5 / 11.4 before, 14.6 / 23.4 and 11.2 / 18.3 after;
dock-launcher scroll 6.2 / 12.6 and 4.9 / 11.9 before, 9.6 / 17.7 and
6.1 / 16.5 after; Glass bar hover 4.6 / 15.1 and 3.5 / 14.0 before,
3.2 / 13.9 and 1.9 / 13.1 after; Desk launcher and Settings scroll within
1 ms. The Settings scroll medians are worse in both runs, but the Settings
surface's render CPU per scroll interaction is lower after (`total_surface_render`
summed per interaction: median 39.5 → 34.9 ms; paint traversal 8.7 → 7.7) and
neither change runs on a toplevel without popups, so this reads as frame-phase
noise; it needs a quiet-machine rerun before anyone builds on it.

**Not done, and why.**

- Reusing a hidden popup's `xdg_popup` across opens (Qt Quick keeps popup
  windows): an `xdg_popup` grab can only be requested before its first
  commit, and hiding destroys the role rather than detaching a buffer, so a reused
  popup would open without a grab. Not attempted.
- Prewarming the Settings window: already rejected for memory (+45 MiB heap,
  see the earlier entry); warm Settings opens commit in 12–14 ms anyway.
- The cold Glass Settings open measured 127 → 312 ms in one early sample
  (render done at 127 ms); the paired cold runs commit at 54–82 ms and it did
  not reproduce.

**Remaining cost.** The creation frame: Desk launcher warm, the navigation
bar's frame that rebuilds with the entering class takes ~41 ms (restyle 4.3,
layout 7.2, the rest `finalize_tree` and the display-list update), then the
popup paints in 4.5 ms and commits as its configure arrives. Backlog items
filed for that and for tooltip `paint_generation` formatting.

**Compositor caveat.** Change 1 waits on the compositor's first configure for
the popup; sway answers within the same turn. Change 2 commits an extra
parent buffer before the parent's frame callback. Both were measured only on
headless sway and need a Hyprland check.

Tests: shell lib 526 pass (new
`popup_frame_painted_before_its_configure_presents_without_repainting`);
elements 418; presentation 125; render lib 512; frontend-runtime 873 / 18
failing, all in the known baseline list, and its other test targets pass.
`closed_popover_subtree_is_skipped_until_it_opens_or_exits` still fails, at its
first assertion: pressing `glassLauncher` in that fixture yields no child
request at all (also with a paint before the apps update, and after ten more
paints 60 ms apart), so it is a fixture or dock-launcher activation drift, not
the dormant-subtree gap these changes touch.

## 2026-12-16 — Idle CPU and memory per profile: cursor fade, metric republication, early poll wakes

`idle` branch (`11e5e74b`, `1b744949`, `501fcde1`, merged with main `2ece0252`) · area: idle scheduling, layout animation, module styles

**Report.** The owner's live shell (`target/release/mesh-shell start`, Hyprland,
`amber-crt` profile with the Liquid Glass theme pinned) used 6.6% of a core on
its main thread at rest (8.0% of a core in all, 30 s of `/proc` thread times,
77 voluntary switches a second), 426 MiB RSS and 70 threads.

**Workload.** Release build, `tools/headless-shell` (sway headless, 1920x1080,
scale 1, GPU path, no UPower/NetworkManager/Hyprland). Per profile: restart the
shell, wait 25 s, then 30 s of summed thread CPU time, the main thread's
voluntary context switches and `/proc/<pid>/status`. One sample per profile and
build; the before column is `7ef214b3`, the after column this branch after the
merge. Other lanes were compiling during both sweeps, so sub-0.3% differences
are noise, and profiles whose meters follow `mesh.system` (Cyanotype, Material,
Prism, Observatory) animate more when the host is busier. `amber-crt-owner` is
the owner's uncommitted profile document (Liquid Glass theme, Google Sans Flex,
Papirus-Dark) copied into the worktree. Repeated samples of the three changed
most: `amber-crt-owner` 7.60 / 8.23 / 10.67% before, 1.27 / 1.57% after;
Material 3.27% before, 1.37 / 1.87% after; Cyanotype 4.73 / 5.87% before,
1.53 / 2.80% after.

| Profile | CPU before | CPU after | Main wakes/s | RSS / anon MiB before | after | Threads before | after |
| --- | --- | --- | --- | --- | --- | --- | --- |
| amber-crt | 1.57% | 1.33% | 9 → 9 | 218 / 106 | 217 / 107 | 58 | 56 |
| amber-crt-owner | 8.23% | 1.27% | 107 → 9 | 218 / 104 | 219 / 108 | 59 | 56 |
| bubblegum | 0.43% | 0.33% | 1 → 1 | 264 / 149 | 265 / 153 | 61 | 67 |
| cyanotype | 5.87% | 1.53% | 34 → 19 | 229 / 115 | 236 / 126 | 67 | 60 |
| desk | 0.07% | 0.10% | 0 → 0 | 214 / 106 | 212 / 105 | 60 | 60 |
| draftboard | 0.23% | 0.17% | 1 → 1 | 244 / 126 | 243 / 128 | 66 | 66 |
| glass | 0.83% | 0.77% | 3 → 3 | 288 / 169 | 280 / 165 | 67 | 57 |
| graphite | 0.17% | 0.13% | 1 → 1 | 227 / 113 | 224 / 112 | 64 | 56 |
| gruvbox-folio | 0.53% | 0.43% | 2 → 2 | 227 / 111 | 228 / 115 | 56 | 56 |
| halo | 0.03% | 0.00% | 0 → 0 | 197 / 89 | 195 / 88 | 56 | 51 |
| island | 0.17% | 0.10% | 1 → 1 | 198 / 89 | 199 / 91 | 59 | 56 |
| kiln | 0.70% | 0.47% | 3 → 1 | 239 / 124 | 242 / 129 | 64 | 66 |
| ledger | 0.43% | 0.43% | 2 → 1 | 224 / 108 | 227 / 114 | 56 | 60 |
| liquid-glass | 0.43% | 0.47% | 1 → 1 | 275 / 158 | 279 / 165 | 59 | 59 |
| material | 3.27% | 1.37% | 24 → 15 | 222 / 108 | 224 / 112 | 54 | 55 |
| meridian | 0.10% | 0.07% | 0 → 0 | 214 / 101 | 215 / 105 | 54 | 55 |
| nocturne | 1.50% | 1.30% | 13 → 13 | 218 / 104 | 217 / 106 | 55 | 57 |
| observatory | 6.47% | 2.80% | 29 → 24 | 234 / 117 | 235 / 120 | 55 | 55 |
| orbit | 0.43% | 0.40% | 1 → 1 | 218 / 104 | 219 / 107 | 57 | 57 |
| paper | 0.03% | 0.03% | 0 → 0 | 200 / 87 | 202 / 92 | 53 | 53 |
| phosphor | 3.87% | 1.77% | 23 → 13 | 225 / 108 | 228 / 113 | 56 | 62 |
| pocket | 0.10% | 0.13% | 0 → 1 | 227 / 113 | 225 / 114 | 56 | 57 |
| prism | 3.57% | 1.50% | 22 → 16 | 227 / 114 | 228 / 117 | 55 | 56 |
| prose | 0.10% | 0.20% | 0 → 0 | 242 / 127 | 243 / 131 | 56 | 56 |
| sorbet | 0.07% | 0.17% | 0 → 1 | 221 / 108 | 223 / 112 | 56 | 57 |
| spool | 0.43% | 0.20% | 1 → 0 | 226 / 112 | 223 / 111 | 56 | 59 |
| switchyard | 0.60% | 0.40% | 1 → 1 | 227 / 114 | 229 / 119 | 56 | 56 |
| tapedeck | 0.23% | 0.07% | 0 → 0 | 225 / 110 | 225 / 112 | 55 | 56 |
| workbench | 1.40% | 0.13% | 5 → 0 | 230 / 114 | 232 / 119 | 55 | 56 |
| zenith | 0.40% | 0.40% | 0 → 0 | 215 / 106 | 213 / 104 | 56 | 56 |

**Causes, with stage profiling (`debug profiling`) and `perf` on the headless process.**

1. *Amber console cursor (the owner's 6.6%).* The cursor toggles a class every
   530 ms. Amber CRT's own theme sets `transition: none`; under Liquid Glass
   the inherited Material default (`opacity 280ms`) faded every blink, so the
   console surface painted 358 frames in 10 s (18 with the profile's own
   theme). Fixed in the module: `.pr-cursor { transition: none }`.
2. *Element metrics rebuilt on every layout-animation frame.* A meter whose
   width follows `mesh.system` glides for 240–420 ms after each 2 s poll. The
   retained layout fingerprint includes the painted box, so each of those
   frames counted as a layout change and rebuilt and fingerprinted the whole
   surface's `elements`/`refs` JSON: `collect_element_metrics` was 34.7% of
   main-thread samples on Material (1,999 Hz, 20 s), `total_surface_render`
   2.29 ms a frame. The fingerprint now carries the final box and a frame that
   changes painted boxes only publishes nothing. Material alone with this
   change: 3.27% → 2.07%.
3. *Frames that move no pixel.* Animator samples are fractional; a 2 px glide
   over 280 ms painted about 17 frames. Samples now snap to device pixels and a
   frame whose samples match what is painted changes no node. Material 2.07%
   → 1.87%, Cyanotype 4.00% → 2.80% (same session, one sample each).
4. *Early poll wakes.* `poll(2)` took the remaining time truncated to whole
   milliseconds, returned up to 1 ms early and the loop spun through
   zero-timeout polls until the deadline passed. Deadline wakes per 10 s:
   Bubblegum 25 → 11, Amber CRT 88 → 20–22, Glass 32 → 11, Draftboard 42 → 13.
   The remaining ones are real timers (`task.every` and service polls).

**Not changed, now in the backlog.** Meters still glide after every poll
(Observatory 2.8%, Cyanotype, Prism, Material 1.4–1.5%: about 2 ms of main
thread per frame, most of it the full-surface repaint of moving boxes);
Phosphor's and Nocturne's stepped `infinite` animations cost 1.3–1.8% at four
frames a second. Timers were already minute-aligned, no visualizer runs at
rest, and Luau GC did not appear in any profile.

**Memory.** Headless RSS is 195–288 MiB, of which 87–169 MiB is anonymous and
108–118 MiB file-backed (the binary's 34–36 MiB, libLLVM 47–53 MiB and
libgallium 11–13 MiB, shared and reclaimable). Nothing here changes it. The
live shell's 426 MiB was: `[heap]` 214 MiB resident plus 86 MiB swapped,
78 MiB of a 99 MiB `wl_shm` pool, 47 MiB libLLVM, 42 MiB other anonymous,
20 MiB binary. Two findings, neither fixed:

- The live shell had no `mesh-scene-render`, `gl0` or `gdrv0` thread although
  Mesa's shader threads existed and `/dev/dri/renderD129` (AMD; `renderD128` is
  NVIDIA) was open: it was presenting through CPU/SHM. Its log goes to a
  terminal and was not read.
- Headless with `MESH_RENDER_GPU=0` at 2880x1800 scale 2, `amber-crt-owner`:
  266 MiB RSS (179 anon, 45 SHM) before, 231 MiB (144 anon, 45 SHM) after, one
  sample each; CPU 11.83% before and 11.23% after. In that mode the cursor fix
  does not help: two blinks a second each repaint the Liquid Glass console
  panel on the raster workers (91% of samples in `RasterReplay::run` →
  `SkCanvas::drawRect`, the SkSL lens on the CPU), about 37 ms of worker time
  a blink. The shell thread itself is at 2.2–2.3%.

The live heap (300 MiB with swap) against 97–100 MiB headless matches the open
profile-round-trip retention item; the session had switched profiles.

**Tests.** `poll_timeout_ms` rounding, `only_painted_box_differs`,
`samples_snap_edges_to_device_pixels` and the element-metrics gate case are
new. After the merge: presentation 127 pass, shell lib 526 pass,
frontend-runtime (`--features test-support`) 892 pass / 18 fail; the 18 names
equal the set failing on `7ef214b3` (875 / 18). No test drives a whole
layout-animation glide and counts presented frames.

**Needs a live Hyprland check.** The cursor fix on the owner's session (expect
the shell thread near 1%, or the CPU-raster cost above if it is still on SHM);
why that session is on CPU/SHM; that meters and sliders still glide smoothly at
fractional scale with pixel-snapped samples.

## 2026-12-16 — Lane 1 (context sets, contract 1.3) against main; gate repaired

Release, `nice -n 19`, machine load 2.5–4. `tools/check-performance` now passes `test-support` to every frontend-runtime run (it failed to compile since `task.every`) and the production icon test expects the symbolic preference (05 §6). The gate then stops at `finalized_memo_and_selector_dependency_profile`, which fails identically on main:

| Metric (3 runs) | main 2ece0252 | lane-1 |
| --- | --- | --- |
| finalized memo speedup | 2.17–2.29× | not reached (asserts first in the same test) |
| selector dependency index, 256 rules, 100k unmatched class changes | 462–465 ms (scan 315–322 ms, 0.68–0.70×) | 437–463 ms (scan 345–370 ms, 0.75–0.81×) |

Lane 1 leaves the index cost unchanged. The pre-existing regression is a backlog item; benchmarks after this one in the gate were not reached.


## 2026-12-16 — GPU faults suspend and retry instead of disabling the GPU path

`gpufix` branch · area: presentation GPU path, scene worker, automation IPC

**Report.** The owner's live shell had no `mesh-scene-render` thread although
Mesa was loaded (idle entry above), and headless runs under compile load logged
`render path: CPU/SHM, GPU disabled at runtime (buffer allocation failed: scene
worker did not complete the frame)` twice.

**Cause.** `GpuPresenter::disable` was permanent and every runtime failure
called it: an incomplete recording, any `SceneSubmitError` (including surface
capacity, which is transient while removed surfaces retire), any
`GpuSceneError` other than busy buffers (including the byte budget), a rejected
import, and a 2 s deadline. That deadline ran from each frame's submission, not
from worker progress. The worker renders one surface at a time, so at startup
or a profile switch the last queued surface waits behind every other surface's
first frame (target allocation, shader compiles); on a machine loaded by
compiles that exceeds 2 s with a healthy worker, and the session then stays on
CPU/SHM. The live session's own log line was not available (it writes to a
terminal), so this is the mechanism the code and the headless warnings show,
not a reading of the live cause.

**Change.** `gpu_health.rs` holds the policy (table in
`docs/renderer-ownership.md`, "GPU fault recovery"): a stall suspends the path
and resumes the same worker when it is idle; a first frame fault costs only
that frame; device faults suspend and start a new worker off the UI thread.
Backoff is 1 s doubling to 30 s, cleared by 60 fault-free seconds; only frame
and device faults count toward disabling (four suspensions, then off, logged
at error level). The stall clock restarts whenever the worker finishes any
render. `shell:render_path` / `mesh-shell debug render-path` report the path,
the reason and the fault history. `MESH_GPU_INJECT_FAULT` plants one fault.

**Verification.** Release build, `tools/headless-shell up amber-crt`
(sway headless, 1920x1080, scale 1, AMD render node `0xe281`), one run each:

| Injection | Log | `shell:render_path` afterwards |
| --- | --- | --- |
| `stall:30:3000` | `GPU suspended (scene worker finished no frame for 2s); retrying in 1s`, then `resumed after` 1.17 s later | `gpu` / `active`, `faults: 1` |
| `error:30` | `GPU suspended (injected GPU fault); retrying in 1s`, then `restarted after` 1.59 s later | `gpu` / `active`, `faults: 1`, one `mesh-scene-rend` thread |

Before this change either fault left the session on CPU/SHM (the old binary
has no injection hook, so that side is from the code, not a run). No frame
timing was measured; the change is to recovery, not to steady-state cost.

**Tests.** New: nine `gpu_health` policy tests, the scene thread's
progress/idle test, the injected-fault parser test and the `shell:render_path`
IPC test. Presentation (`--features gpu`) 139 pass, shell lib 528 pass, CLI 23
pass, frontend-runtime (`--features test-support`) 892 pass / 18 fail, the same
counts as main after the idle merge; this change touches no frontend-runtime
code. No test drives the presenter's suspend and resume against a real worker;
the headless runs above cover that.

**Not changed.** A worker that never returns from a driver call keeps the path
suspended for the session and still blocks shell exit on its join. Surfaces
that fell back keep their CPU canvas until their next paint.

**Needs a live Hyprland check.** Restart the owner's shell on this build and
run `mesh-shell debug render-path` at rest and after a loaded stretch
(backlog).

## 2026-12-17 — Source-digest memo keyed by canonical path (component test mounts)

**Change.** `module_tree_digest_excluding` keys its process-wide memo by the
canonical module root instead of the path as spelled. Each `mesh-shell test`
mount writes a private config in a new temp dir whose `modulesDir` climbs
out with `..`, so every module path was spelled differently per mount; all
231 source digests (SHA-256 over every module file, ~45% of perf samples in
a mount) were recomputed every time, and the 512-entry memo was cleared after
two mounts. Test: `tree_digest_memo_is_shared_by_every_spelling_of_a_path`
(fails with the old key).

**Measurement.** Debug build (`cargo build -p mesh-tools-cli`),
`mesh-shell test modules/frontend/volume-widget`, 5 tests = 5 mounts against
the repo's 231-module graph, 3 runs each.

| | first test | each later test | file wall time |
| --- | --- | --- | --- |
| before | 1.23–1.39 s | 1.19–1.36 s | ~6.3 s |
| after | 1.36–1.37 s | 0.53–0.57 s | 3.55–3.59 s |

Phase timing (temporary instrumentation, removed): `discover_modules`
950–1060 ms → 258–275 ms on later mounts. What remains per mount is resource
preparation (~90 ms) and theme composition (~110 ms); the first mount still
pays the full digest. Release was not re-measured (stage 1 release: 160–190
ms per test, before this change).

## 2026-12-17 — profile-report: CPU availability and indexed activity windows

**Change** (`tools/profile-report`, audit 2026-11-06 §16). `read_perf` keeps
`perf script`'s exit status and last stderr line; a failed decode or an
unreadable sampling frequency (formerly a silent 499 Hz) now reports **CPU
unavailable** with the reason, and a session without `perf.data` is labeled
log-only; CPU columns read n/a in both instead of 0%. Activity windows are
slices of time-sorted samples and stage rows (`Timeline`, `bisect`), with
overlapping windows merged so counts stay exact, instead of scanning every
sample per window. Tests: `tools/test-profile-report.py` (failed decode via a
fake `perf`, n/a labeling, slice parity with a full scan).

**Measurement.** Synthetic sessions, `report_segment` over every window,
Python 3, 3 runs each (min–max):

| samples / windows | before | after |
| --- | --- | --- |
| 10k / 100 | 0.36–0.40 s | 0.01–0.02 s |
| 100k / 1k | 33.8–35.3 s | 0.14–0.18 s |
| 1M / 1k | not run (≈ 10× the row above) | 1.66–1.74 s |

## 2026-12-17 — Keyed lists with nested keyed loops skip unchanged items

**Change.** A keyed `{#for}` whose body holds keyed loops of its own was not
patchable, so any write to its source member, even one that left every item
equal, rebuilt the surface. Such lists now enter the keyed patch path with a
`nested` flag (`KeyedTemplateList::nested`, compiler `patchable_keyed_loop`):
unchanged items stay in place; a changed item still rebuilds, since its inner
loops may change length. Fifteen shipped modules nest loops this way
(notification centres, calendars, settings prefs page, cheatsheet,
keybind-help, …). Tests:
`nested_keyed_list_patches_unchanged_items_and_rebuilds_changed_ones`
(frontend-runtime) and glass-notifications "an unrelated service change
leaves the toasts in place".

**Measurement.** Release harness (`target/harness-rel`), glass-notifications
with one toast, `mesh.notifications` `dnd` toggled, `ui:measure` 4 runs, 3
invocations: before 0.51–0.56 ms with a full `tree_build`, 560 node visits;
after 0.25–0.29 ms, no `tree_build`, 242 node visits (equal to the same
module with the inner loop deleted). Verification: frontend-runtime failure
set equals the baseline (after the theme-selector centring fix, a3ac2ae1);
mesh-core-frontend 126 / 0; mesh-core-elements 426 / 0; 105 module tests.

## 2026-12-18 — `hyprland-keybinds` and `hyprland-display` idle helper spawns

area: backend providers (Luau only). Follow-up to the 2026-12-16 entry above.
`hyprland-keybinds` re-read its three config files every 60 s through
`sh -c` plus three `cat` (4 execs/min). It now resolves `$HOME` once in
`start` (one `sh`), reads the files with `mesh.read_file` and watches each with
`mesh.watch_path`; a rescan runs on every inotify wakeup. A watch that ends
(atomic-replace save: the old inode is gone) or that could not be placed (file
missing) is re-armed by the rescan and the 60 s poll, which no longer spawns.
`hyprland-display` takes the night-light temperature from the hyprsunset it
started itself (`sunset_kelvin`) with no `hyprctl` read; for a hyprsunset it
does not own it re-reads at most every 300 s at idle, and at once on start, a
monitor/config event, or any command. Not measurable in the headless sway
session (no Hyprland signature, so the provider never polls); in Hyprland this
removes the 60 s `hyprctl hyprsunset temperature` (1/min -> 0.2/min when the
user runs hyprsunset, 0 when MESH started it). Trade-off: an external
temperature change shows up within 5 minutes instead of 1 unless a monitor
event or command forces a read.

Measurement: same release binary, `tools/headless-shell` headless sway, Glass
profile, `strace -f --seccomp-bpf -e trace=execve` from process start for
about 225 s (startup included), successful execs touching the keybinds files:
before 5 scans = 20 execs (`sh` + 3 `cat`, 1 scan/min after startup); after 1
exec (the `$HOME` lookup at start), 0 in steady state. All 107 module tests
pass. Not changed: `wf-recorder`'s 30 s `pgrep` (no process-observation host
API; backlog keeps it).

## 2026-12-18 — What the debug inspector left behind, and its release

**Where it went.** Per-mapping `smaps` Rss, headless Glass, release, settled
vs. 15 s after one open/close of the debug overlay: font files +36 MB (203
mapped font files instead of 6), the SHM pool memfd +12 MB (+23 MB after two
cycles), `[heap]` +44 MB. Three causes:

- **cosmic-text loaded every installed face.** Its last-resort glyph fallback
  walks every face until one maps the character, parsing each and mapping its
  file, and `FontSystem` keeps them all for the session. The inspector's
  symbol glyphs (for example `⌖`, which three installed families have) run that
  walk. Idle reclaim now rebuilds the painting thread's font system from the
  published database when more than 32 file-backed faces are loaded
  (`release_unused_fonts`); face IDs survive, so cached layouts and glyph
  images stay valid, and faces still drawn load again on use. This accounts for
  the file pages and most of the heap growth.
- **Idle surfaces stayed on CPU canvases.** A canvas switches between CPU and
  GPU only when its surface paints, so a surface that did not paint after the
  overlay closed kept its CPU canvas and SHM buffers. The render loop now
  repaints every surface when the overlays start or stop needing CPU pixels.
- **The SHM pool never shrank.** Freed slots keep their pages in the pool's
  memfd. A surface that presents through dmabuf now drops its SHM buffers, and
  the shared pool is replaced by a minimal one once no surface holds any.

**Measured.** Release build, `tools/headless-shell` Glass at 1920×1080 scale 1,
GPU path, overlay toggled with `shell:debug_overlay`, 6 s open, sampled 15 s
after each close, three cycles, two sessions per binary, MiB:

| Step | Before VmRSS | After VmRSS | Before RssAnon / File / Shmem | After RssAnon / File / Shmem |
| --- | --- | --- | --- | --- |
| Settled | 293–300 | 298–299 | 170–177 / 123 / 0 | 176 / 122–123 / 0 |
| Open (1st) | 396–401 | 349–350 | 224–229 / 159 / 12 | 211 / 120–121 / 17 |
| Closed, 1st | 384–389 | 310 | 212–217 / 159 / 12 | 189 / 120–121 / 0 |
| Closed, 3rd | 402–408 | 310–311 | 219–225 / 159 / 23 | 189–190 / 120–121 / 0 |

A close now returns to 11–13 MB above the pre-open level and does not grow
across cycles. The same build without the repaint (one session): closed
318/332/335 MB, Shmem 12/23/23, since surfaces that never repaint keep their SHM
buffers. Screenshots before the open and after the close differ in 73 pixels
(the clock), and `shell:render_path` reports the GPU path after the close.

Tests: render lib 514 passed (new
`idle_release_unloads_the_faces_a_fallback_scan_loaded`), presentation lib
(`--features gpu`) 139 passed, shell lib (`--features gpu --skip live_`) 528
passed, none failed.

Remaining: ~13 MB RssAnon after the close, not attributed; the hidden
inspector keeps its retained tree and script state by design.

## 2026-12-18 — Changed items of nested keyed lists patch in place

**Change.** Follows the 2026-12-17 entry, which left unchanged items of a
keyed list with nested keyed loops in place but rebuilt the surface when an
item changed. Now the compiler records each nested list's inner keyed loops
(`KeyedTemplateList::inner_loops`) when their iterables and keys read only
loop variables, so the inner key sequences depend on the item alone. Nodes of
inner iterations carry the enclosing item's `KeyedTemplateItem`, and every
locals layer records its loop iteration (`TemplateLocals::origin`). A changed
item is expanded against the old and new value
(`rebind_nested_keyed_item`). If every inner loop keeps its key sequence,
each node's locals are rebound from the new item (one shared `Arc` per inner
iteration) and only its bindings are re-evaluated, through the same
dirty-set and restyle path as flat keyed lists. Any inner key change, or an
inner loop over a call or script member, still takes the narrow rebuild.
Tests: `nested_keyed_list_patches_changed_items_whose_inner_keys_hold` (an
in-place deep write and a replaced item patch with pixels equal to a forced
rebuild under a held `ManualClock`; an inner append, reorder, emptying and
refill rebuild; a patched inner button's handler captures the new item),
`nested_keyed_loop_over_a_member_rebuilds_when_it_changes`, and
glass-notifications "an edited toast with the same actions is patched in
place".

**Measurement.** Release `mesh-shell test` (`target/lanes/release`), with
glass-notifications showing one toast with two actions, and its summary
toggled through `mesh.notifications`. `ui:measure` ran 4 runs per
invocation, with 3 interleaved invocations each. Before is the same binary
with the inner key written `tostring(action.key)`, which takes the rebuild
path. The machine was shared with other build lanes, so the times are noisy
and the counts are what matter.

| | render (medians across invocations) | `tree_build` | node visits |
| --- | --- | --- | --- |
| before (item rebuild) | 0.97–1.36 ms | 0.35–0.53 ms | 851 |
| after (in-place patch) | 0.42–0.63 ms | absent | 395 |

Verification: the frontend-runtime failure set equals the baseline (17 known
failures; `showcase_workspaces_mount_their_localized_controls` now passes).
mesh-core-elements 428 / 0. The only mesh-core-frontend failure is
`shipped_settings_surface_compiles_with_local_pages` (watched-path count 7
vs 6), which is in the settings module and outside this change. 108 / 108
module tests pass.

## 2026-12-18 — Settings' first-open icons: cheap host-theme misses and idle icon prewarm

**What dominated.** Per-name lookup cost, not the resource worker's pacing.
A temporary trace (job submit/start/end, XDG find time per name) on headless
Desk, first Settings open: all 21 resolution jobs were submitted within 5 ms of
the show and the worker ran them back to back, each 55–60 ms. Every job made
two host-theme misses (`<name>-symbolic`, then `<name>`) of 27–34 ms each. The
configured host theme (`Breeze_Light`) is not installed, so `icon` fell back to
hicolor, whose `index.theme` lists 649 directories; with four base directories
that is 2,596 pairs × 3 extensions, stat'ed twice per miss (exact-size pass,
then the distance pass), through NixOS profile symlinks. Only 1,300 of the
pairs exist and they are 693 distinct directories holding 576 files. The theme
index parse was already off this path (`index=0.00ms`). The icons end up as
Material Symbols glyphs; the host misses were pure overhead.

**Fix.** (1) `HostIcons` (`mesh-core-icon/src/host_theme.rs`) reimplements
`icon::Icons::find_icon` at scale 1 over a per-theme chain plan built once per
resource revision: only directories that exist, deduplicated by (dev, inode),
each probed once per lookup through its canonical path. A test compares every
name × size × theme against the crate on a fixture with missing, symlinked and
shared directories. (2) The XDG cache stores a miss for every size, so the
mount-time declared-icon check (24 px) also answers the 16 px nav lookups.
(3) A hidden window-capable surface, which the idle prewarm does not paint,
now resolves its templates' literal `<icon name size>` pairs on rayon
(`prepare_hidden_icons`), filling the registry cache its first paint reads.

**Measured.** Release `mesh-shell` (shared lane target, LTO per workspace
profile), `tools/headless-shell` Desk 1920×1080 scale 1, `restart desk`,
wait-idle + 3 s, `shell:show_surface:settings`, `grim` every ~100 ms, nav and
header icon rows compared with a frame 1 s after the last shot (20 icons).

| | before (4 runs) | after (3 runs) |
| --- | --- | --- |
| icons in first shown frame | 1/20 (all four) | 20/20 (all three) |
| all 20 icons present | 1.15–1.42 s after show | first frame, 0.13–0.16 s after the IPC |
| icon lookups after show | 21 jobs | 0 |
| host-theme miss, median (p90) | 27.5–28.5 ms (34) | 3.5–3.9 ms (5.3–6.7) |
| first lookup (index + plan) | 72–103 ms | 62–72 ms |
| startup bar icon jobs, first submit → last end | 508–594 ms (8 jobs) | 133–140 ms |

Without the prewarm (Settings opened before idle) the same 21 jobs would cost
about 21 × 2 × 3.5 ms ≈ 150 ms of worker time instead of ~1.2 s; not measured
separately.

Not tried: listing small theme directories into name sets (hicolor would drop
to hash lookups), because a listing goes stale within a resource revision and a
newly installed app icon would then be cached as missing; a theme index
rebuilt on host icon changes would allow it.

Final binary without the trace, two more runs: 20/20 icons in the first shown
frame both times. Tests: `mesh-core-icon` 43 passed (new
`lookups_match_the_icon_crate`, `misses_are_cached_for_every_size`);
shell-adapter 10 passed; shell lib (`--skip live_`) 528 passed;
frontend-runtime (`test-support`) 903 passed / 17 failed, every failure either
in the lane baseline list or failing identically on the base commit (10 Glass
launcher/popup tests); `mesh-shell test` 110 passed.

## 2026-12-18 — Output placement per-turn cost

New per-turn work: `reconcile_output_placement` runs once per event-loop turn
and returns early when a hash of (outputs revision, `shell.outputs`, retiring
set, each component's surface id, output root and placement hint) is unchanged.
Workload: release `output_placement_turn_cost` (`mesh-core-shell`, ignored
test); 4 roots in `every` mode on 3 outputs = 12 components; 20,000 unchanged
calls × 7 samples, on a machine running other lanes' builds. Median 750 ns/turn,
range 717–876 ns. No baseline: the work is new and resolves nothing unless
outputs, settings or a root's placement change.


## 2026-12-20 — Selector dependency index O(1) lookup repair (`finalized_memo_and_selector_dependency_profile`)

Root cause of the regression from `af5639dd`: `StyleRuleIndex::changed_dependencies_preserve_matches`
(`crates/core/ui/elements/src/style/resolve/index.rs`) called `self.is_for(rules)` on every lookup,
performing an O(R) `rules_snapshot == rules` deep comparison across all 256 rules on each of the
100,000 iterations (~462 ms, 0.68–0.70× vs scan). Also switched owned/temporary immutable indexes
(`StyleResolver::theme_dependencies_preserve_matches`, `restyle_subtree_for_ids`,
`resolve_node_style_with_attrs*`) from `StyleRuleIndex::new` to `StyleRuleIndex::for_owned_rules`,
and guarded the `state_to_rules` loop when `changed_state == 0`. `is_for` and `ensure_index` keep
their full snapshot validation once per pass (`rule_index_rebuilds_after_in_place_declaration_and_selector_edits`
still passes).

Workload: release `mesh-core-elements` `finalized_memo_and_selector_dependency_profile`
(`--ignored --nocapture --test-threads=1`, 256 rules × 100k unmatched class changes; 513 nodes × 200
rebuilds), 3 runs:
- `selector_dependency_update_speedup`: **59.01×–61.73×** (index **6.70–6.80 ms** vs scan
  **400.99–413.84 ms**; before: 0.68–0.70× / ~462 ms; gate `>= 4.00×`).
- `finalized_memo_speedup`: **2.20×–2.33×** (memo **41.18–42.46 ms** vs full **93.46–96.41 ms**;
  gate `>= 1.50×`).
- `mesh-core-elements --release --lib style::`: 220 passed, 0 failed.

## 2026-12-23 — Popover lifecycle frames report only the nodes the class restyles

**Problem.** Every node of an entering or exiting popover gets the lifecycle
class, and all of them were reported as restyled even when their matching rules
had not changed, so layout, accessibility and the display list redid the whole
popover. `restyle_targets_by_path` now takes a `quiet` set: a target in it whose
style is reused is not reported. Descendants with keyframes still join the
animation scope, because a closed popover's are not sampled.

**Rejected.** Restyling only the popover root. Descendants carry the class
themselves (`.bubble-options-motion.mesh-surface-entering`), so their entrance
styles were lost; three existing tests caught it.

**Workload.** `glass_first_open_profile`, release, CPU raster, Glass dock
launcher in a 2880×180 surface, 150 installed apps. The profile never sent the
entering marker, so it could not see this path; it now paints and times the
marked frame and the one after. 8 alternating runs per build, rounds 1–4 of
each (n = 32), 2-core quota on a laptop in use. ms, p50 [min–p90]:

| Frame | Before | After |
| --- | --- | --- |
| Entering | 4.454 [2.145–5.226] | 2.110 [1.185–3.141] |
| After entering | 2.144 [1.851–3.408] | 0.788 [0.635–1.157] |
| Dock paint (unchanged path) | 1.155 [0.431–1.819] | 1.147 [0.678–1.550] |
| Popup paint (unchanged path) | 1.106 [0.620–1.977] | 0.986 [0.866–1.747] |

Not measured: Desk's launcher, the GPU path, or click-to-commit latency.

Tests: elements 442 and frontend-runtime 944 passed, 0 failed, including
`popover_lifecycle_frames_restyle_only_nodes_the_class_reaches`.

## 2026-12-23 — The Glass clock-tick gate draws a new time on every sample

`d9_glass_clock_tick_p90_ms` and `glass_bar_clock_tick_profile` ran their ticks
back to back on the wall clock, so nearly all of them drew the same minute. They
now hold the script clock and move it to the clock task's next deadline, and the
gate fails if a tick leaves the rendered text unchanged. This changes the
workload, not the product: earlier values of the metric are not comparable.

Release, CPU raster, 2880×100, 2-core quota on a laptop in use, three runs: gate
p50 0.88–0.97 ms, p90 1.19–1.32 ms (n = 60 each, limit 16.667 ms); profile p90
0.89–1.73 ms over nine 60-tick runs. The 2026-12-14 live probe read about
1.1–1.5 ms per changing tick.

## 2026-12-23 — Desk launcher creation frame and load-runner cost, measured live

Release build of `f5d892f40`, `tools/headless-shell` (sway headless, 1920×1080,
scale 1, GPU path), 2-core quota on a laptop in use.

**Desk launcher.** `MESH_INPUT_LATENCY=1`, 13 pointer opens, 54 applications.
Warm (n = 12), ms, median [range]: creation frame 3.8 [3.2–7.1], of which
restyle 1.3 and display list 0.5; popup paint 3.1 [2.6–4.8]; click to first
commit 21.0 [19.2–31.4], to presented 26.0 [24.9–32.6]. Cold (one sample):
creation frame 8.9, popup paint 24.0, commit 53.7. The
[2026-12-16 entry](#2026-12-16--input-to-commit-latency-popups-present-on-configure-accessibility-walks-once)
had about 41 ms for the warm creation frame. No build from before today's
lifecycle change was run beside this one, so the difference is not attributed
to it: other work and the machine's load changed in between.

**`@mesh/load-runner` in a copy of the Glass bar.** Whole-process CPU, three 12 s
samples after 25 s, % of a core: no runner 0.42–1.17; asleep 0.33–1.50; walk
2.75–3.92; run 3.08–4.17; sprint 5.92–8.08. At a sprint the shell drew about 9
frames a second, one per pose, with 3.3% on the shell thread and 1.8% on the
scene thread. Asleep is free within noise; moving is not, so shipped bars do not
host it and it stays opt-in.

## 2026-12-23 — Equal custom-property maps share storage

**What was seen.** `perf` (DWARF stacks) of the shell thread over five warm Desk
launcher opens: 5.8% inclusive in `HashMap<String, StyleValue>` equality, from
`ParentInheritedStyle` and `FinalizedStyle::same_environment`. A node that
declares variables rebuilds an equal map on every restyle, so each descendant's
pointer check missed and compared by entry; `FinalizedStyle` also deep-cloned
the component's prop map for every node.

**Change.** `CustomProperties::new` returns the live value with the same entries
when this thread already holds one (weak table by fingerprint, contents
verified). The resolver shares one `CustomProperties` of its props among the
finalized styles it records.

**Measurement.** Release, headless sway 1920×1080, GPU path, Desk, 54 apps,
eight warm launcher open/close cycles per session, user instructions of the
shell thread per cycle, six old/new session pairs, three in each order: 552–597M
(median 565M) → 531–557M (median 547M), about −3%, lower in every pair. Thread
CPU time was 219–307 ms → 193–263 ms per cycle, lower in five of six pairs but
too noisy on a laptop in use to quote as a speedup. `d9_theme_switch`,
`glass_bar_rebuild_profile`, `glass_first_open_profile` and
`launcher_typing_profile` do not move beyond noise (within 0.4% of instructions
for the three stable ones), so this matters only where deep trees restyle under
nodes that declare variables.

`navigation_hover_profile` asserted four popover triggers and had been panicking
since the Desk bar gained a fifth; it now asserts that popovers open. Current
release baseline, CPU raster, 25 cycles × 5 triggers: step p50 0.399 ms, p90
0.501 ms (one run).

## 2026-12-23 — Recomputed lists reuse the rows they keep

**What dominated.** `perf` (DWARF stacks) of `launcher_typing_profile`, 300 apps,
`MESH_TYPING_QUERY="n 2"`, 60 rounds: 49% of keystroke samples were in
`Computeds::recompute`, of which 57% converted the filtered list from Luau to
JSON through serde, 17% dropped and compared the result, and 23% ran the
module's Luau. Building the `{#for}` rows was 5.5% of all samples, and style
resolution under a tenth of that, so the backlog's row memo for structural
changes is not worth its handler and state tracking; the item is removed.

**Change.** A recomputed list is matched against its previous data in place.
An equal list converts nothing, a filtered or widened one clones the surviving
rows and converts the rest, and other flat record lists use the bulk reader
that plain globals already used. Published values share storage with the state
instead of being copied into it. `a_recomputed_list_publishes_what_a_first_evaluation_would`
compares each path with a fresh evaluation.

**Measurement.** Release test binary, CPU raster, 300 apps, 20 rounds, six
alternating runs per build, 2-core quota on a laptop in use, last-round
keystroke median [range], ms:

| Query | Keystroke | Before | After |
| --- | --- | --- | --- |
| `n 2` | `n` | 4.27 [3.55–4.45] | 2.85 [2.65–3.26] |
| `n 2` | space | 3.98 [3.22–4.71] | 3.23 [2.26–3.66] |
| `n 2` | `2` | 10.23 [9.57–11.92] | 9.79 [8.28–11.23] |
| `applic 21` | first six | 3.63–4.05 | 2.66–3.20 |
| `applic 21` | last three | 2.11–6.66 | 2.48–6.56 |

User instructions for the whole `n 2` run: 11.05G → 9.46G (−14%, spread under
0.3%). The last three `applic 21` keystrokes leave the list empty or nearly so
and do not improve; its instruction counts varied too much to compare.

## 2026-12-23 — The Luau translation gate requires "not slower"

`luau_translation_hit_speedup` (2026-11-26, "Text-only translation hits") was
gated at 1.25×, a figure measured on one machine. The same release workload,
1,500 batches of 160 Slovak Settings labels, gives:

| Machine | Runs | Speedup |
| --- | --- | --- |
| AMD Ryzen 7 7840HS, 2-core quota | 4 | 1.32–1.33× |
| GitHub `ubuntu-latest` | 5 failed `main` pushes | 1.06–1.09× |

The call into and out of the VM is common to both lanes, so the ratio measures
the CPU as much as the lookup. The minimum for this lane is now 1.0×.
`template_translation_hit_speedup`, which has no VM crossing, keeps 1.25×
(3.31–3.45× on the laptop).

## 2026-12-23 — Correction: the launcher keystroke profile lost its deep stacks

"Recomputed lists reuse the rows they keep", above, attributes 49% of keystroke
samples to `Computeds::recompute` and 5.5% to building `{#for}` rows. The
recording kept 16 KB of stack per sample, which cannot unwind from a nested
tree build to the test function, so those samples were missing from the
keystroke total. The before/after timings and instruction counts in that entry
do not depend on it and stand.

Counting by function over every sample outside setup (release, same workload,
60 rounds, 64 KB of stack, 8,376 samples, with the row reuse in place):

| Work | Share |
| --- | --- |
| Any tree build | 35.5% |
| of which `{#for}` rows | 10.7% |
| Input handler | 16.7% |
| of which `Computeds::recompute` | 13.0% |
| `finalize_tree` | 13.2% |
| CPU raster | 10.6% |

The row share is a lower bound, since some build samples still lose their
callers. Stage timers put `tree_build` at 3.9 ms of an 8.9 ms structural
keystroke, 2.3 ms of it in the launcher instance. The row memo is therefore
worth having, and its backlog item is restored. To profile tree builds, record
with `--call-graph dwarf,65528` and do not filter by a caller near the root.

## 2026-12-24 — Structural list changes rebuild one instance and reuse item-pure rows

`51de2f08a` · area: template build. A keyed `{#for}` whose body reads only its
item keeps its built rows by key and reuses those of equal items, with
finalized styles; up to 64 departed rows are kept per loop, and loops over 512
rows are not remembered. A structural change in the own state of an embedded
instance rebuilds that instance instead of the surface template, except for the
root, loop-repeated instances, ones without a bound prop and ones holding slot
content.

`launcher_typing_profile`, release test binary, CPU raster, 300 apps, 20
rounds, configurations interleaved through the test-only
`MESH_KEYED_ROW_MEMO_OFF` and `MESH_INSTANCE_REBUILD_OFF` switches, two-core
quota with other builds running. Median [range] in ms, structural keystroke:

| Workload | Neither | Rows only | Instance only | Both |
| --- | --- | --- | --- | --- |
| `n 2`, key `2` (5 runs) | 7.84 [7.36–8.06] | 6.79 [6.77–7.13] | 6.57 [6.46–8.24] | 6.04 [5.16–7.77] |
| `applic 21`, 7th key (4 runs) | 6.0 [5.41–6.46] | 5.8 [5.54–6.36] | 5.0 [4.37–5.11] | 4.4 [4.03–4.46] |
| `z` (4 runs) | 5.66 [4.81–6.17] | 5.6 [4.91–5.99] | 4.8 [4.07–6.88] | 4.5 [3.82–6.06] |

The `n 2` and `z` ranges overlap; only `applic 21` separates cleanly. Cold, one
round: 9.96–11.62 with neither, 9.64–11.25 with both plus one 21 ms outlier, so
no measurable gain. Non-structural keystrokes are within noise. Memory of the
retained rows was not measured. Test:
`keyed_rows_that_read_only_their_item_are_reused_across_structural_changes`.

### 2026-12-24 — Correction: the keyed-row timings above are provisional

The table in [the entry above](#2026-12-24--structural-list-changes-rebuild-one-instance-and-reuse-item-pure-rows)
was taken at 01:19–01:22 with outside load on the machine; its ranges are wider
than an earlier run at 01:04. Read the medians as direction only until the four
interleaved configurations are repeated on a cool, idle machine.

## 2026-12-24 — Idle CPU from title changes and memory after interaction

`cb9df5dda`, `6a2360ab2`, `d9765afaf`, `74e04f579` · release build, headless
Island at 2880x1800 scale 2, `tools/headless-shell`. Other builds were running
(load 3–4), and the CPU figures predate the merge with the per-window list.

**Idle CPU.** Hyprland repeats `activewindowv2` whenever the focused window's
title changes, and `hyprland-apps` and `hyprland-wm` answered each with
queries. They now ignore the repeats, and a stream hook may return `false` to
skip converting an unchanged state. A fake Hyprland socket sent 10 title
changes a second; whole process, three 20 s samples a session:

| | Before (2 sessions) | After (3 sessions) |
| --- | --- | --- |
| 10 title changes/s, % of a core | 2.75–3.24 | 1.26–1.55 |
| No title changes, % of a core | 0.1–0.3 | not remeasured |

The live shell showed 94 `mesh-host-io` wakes a second against 94–110 in this
setup, so title changes are the likely live cause; that is inferred.

**Memory.** Idle reclaim ran only after a surface changed visibility. Island
morphs its panels inside one visible surface and never scheduled it. It now
also runs 10 s after the last click, key, scroll or touch, expires `mlua`
registry slots and collects the shared Luau realm. RssAnon, MiB:

| | Before (2 sessions) | After (3 sessions) |
| --- | --- | --- |
| Fresh | 92–94 | 92–94 |
| After three rounds of ten panels | 168.4, 172.6 | 149.6, 150.4, 156.2 |

It is flat across rounds instead of growing. Registry expiry with the
collection frees about 1 MB a round in 3–4 ms, so S11-PERF-24 was real but
small; the rest was not split by cause. At most four idle `mesh-host-io`
threads remain after a burst, and measured pitches of windowed lists that left
the tree are dropped (S10-PERF-32). The live 354 MB was not reproduced.

Tests on the merged code: `mesh-core-scripting` 563 passed; windowed-list tests
19 passed. Shell `runtime::` tests, 64 passed, ran before the merge.

## 2026-12-24 — The DOS prompt's cursor blinks in CSS

`prompt-shell` toggled a class from a 530 ms `task.every`, which kept the shell
busy. A stepped CSS animation replaces it. Release build, headless `prompt`
profile at 1920x1080, 25 s settle, 15 s samples, alternating, % of a core:
timer 6.66–7.00 (6 samples, 2 sessions), CSS 0.73–0.93 (6 samples, 2 sessions).
Screenshots 0.4 s apart show the cursor on and off.

**Rejected:** the same change in `amber-console`: timer 0.93–1.06, CSS
0.73–0.93 (3 samples each), too small to matter. So the timer is not costly by
itself; at 1.9 ticks a second `prompt` spent about 30 ms a tick, cause open.

## 2026-12-24 — Idle CPU of every profile, and meters that no longer glide

**Survey.** Release build of `48236e40d` with the modules of `0137a11e1`, one
headless process at 1920x1080, each profile switched to, settled 14 s and
sampled for 12 s, one sample each with other builds running. Mean over 49
profiles 0.43% of a core. Above 1%: observatory 2.58, wayhorn 1.50, material
1.41, phosphor 1.33, nocturne 1.16, cyanotype 1.16. Island 0.16, glass 0.41.

**Change.** `transition: none` on the system meters of `frost-shell`'s desktop,
`material-workspace` and `observatory-instruments`. The theme's default
transition slid each bar for 240–420 ms after every 2 s reading, and a moving
box repaints its whole surface. Same setup, three samples per profile in one
session per variant, % of a core:

| Profile | Before | After |
| --- | --- | --- |
| wayhorn | 1.08–1.16 | 0.33–0.58 |
| material | 1.25–1.41 | 0.41–0.50 |
| observatory | 3.25–4.41 | 1.41–1.83 |

The bars now jump to each reading.

## 2026-12-24 — The per-window list undid the title-change saving; fixed

Correction to [the idle CPU entry](#2026-12-24--idle-cpu-from-title-changes-and-memory-after-interaction):
its "after" figures predate `mesh.wm`'s window list. On merged `main` ten title
changes a second cost 3.18–3.52% of a core (1 session, 3 samples), as much as
before the fix, because the active window's title bypassed the 500 ms title
limit and published the whole list each time. `a9a8b67c9` holds a title-only
change of the active window for the same timer. Same setup (headless Island,
2880x1800 scale 2, 20 s samples, load 3–4): 1.37–1.67% (3 sessions, 8 samples),
and 0.13–0.31% without title changes (2 sessions, 6 samples). The "with" build
also held uncommitted size changes, so it is not a pure A/B.

**Profile switching.** All 49 profiles twice in one process, one session per
build, RssAnon in MiB: 163 to 231 over one pass before the footprint commits;
on merged `main` 164 to 226, then 240 to 288 on Glass between the first and
second pass. The commits recover nothing measurable here. Live heap on Glass is
flat between passes (213, 215 MiB), so the first pass fills retained data that
plateaus and the second-pass growth is memory glibc keeps: its free total went
from 55 to 110 MiB.

**Rejected:** dropping cached parses of inactive components: 5–12 MiB less live
heap on many profiles, 226 against 225 at the end, no RSS gain.

### 2026-12-24 — Instance-scoped rebuild turned off

The rebuild from [the keyed row entry](#2026-12-24--structural-list-changes-rebuild-one-instance-and-reuse-item-pure-rows)
is off on `main`: its regression test found a frame that differs in pixels from a
full template build. Later interleaved runs also put its gain at 0.4–1.1 ms a
structural keystroke (8.23 to 7.16, 5.52 to 4.81, 6.88 to 6.14 ms, 6 runs each,
overlapping ranges), less than first logged.

## 2026-12-24 — Rejected: keyed row reuse and instance-scoped rebuild

Both features of the keyed row entry above are removed from `main`.

| Approach | Measured | Why rejected |
| --- | --- | --- |
| Reuse built rows of a keyed `{#for}` by key | 0.4–0.8 ms on two warmed launcher keystrokes on top of instance rebuild, nothing on `z` or cold | About 1.2 MB RSS for a second copy of live rows, whatever the retention bound |
| Rebuild only the component instance whose own state changed | 0.4–1.1 ms on warmed structural keystrokes, ranges overlapping (8.23 to 7.16, 5.52 to 4.81, 6.88 to 6.14 ms) | The frame after adding a row and toggling a condition differed from a full build in 698 pixels, all in the child's text column; reproduced twice, cause not found |

## 2026-12-24 — Memory after panels and profile switches

**Changes.** Idle reclaim drops scene recordings of nodes that left the tree and
rounded-clip masks nothing draws. glibc's mmap and trim thresholds are pinned at
256 and 128 KiB, because it raises them after large frees and then keeps
multi-megabyte rasters in arenas it cannot trim. Sixteen dependencies off the
frame path build for size, and the TIFF, TGA, PNM, QOI, HDR, OpenEXR, DDS and
farbfeld decoders are gone.

Release builds, headless, private memory (RssAnon) in MiB. Island: three rounds
of ten panels, three interleaved sessions per build. Profiles: all 49 switched
through twice in one process, read on Glass 30 s after each pass, one session
per build. Other compiles were running.

| | Before | After |
| --- | --- | --- |
| Island, fresh | 94.6–96.6 | 93.3–95.6 |
| Island, after the panels | 151.2–158.6 | 140.7–142.1 |
| All profiles, pass 1 | 247.8 | 226.5 |
| All profiles, pass 2 | 306.7 | 224.0 |
| Binary | 65.7 MB | 63.1 MB |

"Before" is `de988aeef`, which also lacks the second core batch and the glass
tone work, so the difference is not only these changes. Earlier builds of `main`
read 270 and 275 on pass 2. A fresh Island still needs about 95 MiB private and
109 MiB file-backed pages (driver, LLVM, the shell's own code), so no order of
magnitude is available here. Pinned thresholds raise page faults: 40,000 to
56,000 in the Settings page-switch profile, 14,500 to 23,000–33,000 in dock
hover; instruction counts did not change beyond noise.

**Rejected:**

| Approach | Measured | Why rejected |
| --- | --- | --- |
| mimalloc 3.5.3, preloaded | 353 MiB after Island panels, glibc 151–157 | More than twice the memory |
| jemalloc 5.4.0, two arenas, 2 s decay | 164 MiB after Island panels; 270 and 276 over the profile passes | No better than glibc |
| Stripping symbols | 10.5 MB of disk, no memory | Backtraces and core dumps lose function names |

## 2026-12-24 — Main workload gates on the merged tree

The D9 workloads and the Settings scroll gate, three runs each, on `1ea5f3247`
(the tree of merge `248d4a837`), release test build, one test thread, CPU quota
200%, no compositor, load 7–8 from other programs. All within their limits:

| Gate | Runs | Limit |
| --- | --- | --- |
| hover p90 | 1.28–2.39 ms | 16.667 |
| service update p90 | 3.39–4.39 ms | 16.667 |
| scroll p90 | 2.63–3.19 ms | 16.667 |
| Glass dock frame p90 | 4.56–5.03 ms | 16.667 |
| Glass clock tick p90 | 1.59–2.36 ms | 16.667 |
| popover open p90 | 2.36–2.56 ms | 100 |
| theme switch p90 | 14.94–16.36 ms | 100 |
| Glass dashboard open p90 | 21.07–22.95 ms | 100 |
| idle wakeups a minute | 30 | 30 |

The binaries were run directly: `tools/check-performance` builds each package
with its own feature set and ran out of disk before measuring. Its other gates
have not run on this tree.

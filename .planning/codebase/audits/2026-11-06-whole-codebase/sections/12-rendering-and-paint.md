# Section 12 — Rendering and paint

## Scope and coverage

Reviewed 2026-12-24 against commit `5d79522da`. This report replaces the
2026-11-07 interim text for this section (kept in git history) and carries the
status of every interim finding forward.

Read-only: no builds, tests or benchmarks ran. The section now holds 100
tracked text files (91 Rust and manifest files, eight SkSL shaders, one README)
and 66,176 lines of Rust; the inventory in [00-coverage](../00-coverage.md)
lists 78 and misses 22 files added since.

Two reviewers read their slices in full across all three layers: the retained
display list and paint identity (slice A), and the Skia painter with its text,
icon and image resources (slice B). The lead re-verified each interim finding
and the findings marked **lead-verified** below at the cited lines; findings
marked **reviewer-traced** were traced end to end by one reviewer and not
re-read by the lead. The third slice (GPU scene path, prepared scenes,
backdrop, adapters and the painter test suite) lost its reviewer to a usage
limit; the lead covered only its recording cache, adapters and fixtures, so
**that slice is still open** and the section is not complete. Exact coverage
is in [File coverage](#file-coverage).

Second pass, 2026-12-24, against `6d8a638ce` (lane audit-d, one reviewer,
source only). It read the open GPU slice in full for production code:
`scene_thread.rs`, `gpu.rs`, `gpu/scene.rs`, `surface/backdrop.rs` with
`backdrop/{lens_cache,live,rim_cache}.rs` and six of the seven backdrop
shaders, `surface/blur_cache.rs`, `surface/crossfade.rs` and
`surface/painter/background_tiling.rs` with its caller. It found nothing that
ends the process or loses a frame in normal operation; the findings are
S12-LOGIC-38, S12-PERF-34 and S12-DEAD-34, and the checks that held are under
Refuted suspicions. S12-LOGIC-32 and -35 were fixed on `main` after the first
pass (2026-12-24 log); they were not re-read. Other lanes are changing the
backdrop tone filter (`backdrop.rs:589-637`: `ADAPT_SKSL`, `glass_tone`,
`vibrancy`) and allocator use, so a branch may differ there. Still open: the
GPU, scene-thread, backdrop and painter test suites.

## Process tree

Retained widget deltas update display entries and commands, replay spans and
damage (`display_list/`). `paint_input.rs` derives one paint fingerprint per
node for both the render-object dirty summary and the display-entry signature.
CPU sessions paint into retained pixels or defer immutable pictures to raster
workers. A GPU `SceneCanvas` records a complete immutable scene that pins its
images; `SceneNodeCache` reuses per-node recordings by node identity, scale,
clip, origin and module, bounded to 4,096 nodes and 16 MiB. Resource workers
publish icon, glyph and image results to the requesting paint consumer. A
process-wide completion epoch, the resource revision and the consumer's own
completion generation decide whether a surface's recordings are still valid.
Presentation owns buffers, protocol and commit.

## Performance findings

- **S12-PERF-22 — Switching font alias sets advances the global completion
  epoch. Still present; source path confirmed, cost unmeasured.**
  `surface/text.rs:1548-1568` (`TextEngine::set_font_aliases`) calls
  `crate::prepared_scene::resource_completed()` whenever the active alias map
  differs from the previous one, although its own doc comment says "no cache is
  cleared here". The shell installs the owning module's aliases before every
  surface paint (`shell/src/shell/runtime/render/mod.rs:943` and `:1949`,
  `set_shared_font_aliases(shared_reference_aliases_for_module(..))`).
  `SceneNodeCache::sync_resources` (`prepared_scene/node_cache.rs:98-111`)
  compares `(revision, resource_completion_epoch(), completion_snapshot())` and
  clears the whole cache when any differs, on `begin` and on every `get`. Two
  visible surfaces whose modules resolve different alias maps therefore drop
  each other's recordings on every alternating paint. `NodePaintKey`
  (`node_cache.rs:25-37`) has no alias-set identity, so the epoch bump is the
  only thing keeping a recording made under alias set A from replaying under
  B; it cannot simply be deleted. Recommendation: add `alias_set_id` (already
  interned in `text.rs:1553-1563`) to the recording key and stop bumping the
  global epoch. Benchmark: two stable 1,000-node GPU surfaces with distinct
  alias maps painted alternately, against identical maps; record
  `ScenePreparationMetrics.reused_nodes`/`recorded_nodes` and recording CPU
  p50/p95, and assert glyph faces stay correct after a real alias change.
  Whether any shipped pair of modules resolves different alias maps was not
  checked. New (not in the backlog).

- **S12-PERF-21 — Global resource-completion epoch. Narrowed since the interim
  report; remainder still present, unmeasured.** Pending-job rejection is now
  per consumer: `SceneNodeCache::insert` (`node_cache.rs:164-171`) asks
  `completion_snapshot().pending_requests()` and falls back to the global
  `resources_pending()` only for a consumer without tracking, and the
  completion generation is the consumer's own (`resource_broker.rs:75-85`).
  What remains global is `RESOURCE_COMPLETION_EPOCH` (`prepared_scene.rs:14-23`),
  advanced by image-page publication (`surface/image_pages.rs:38-40`), a font
  database replacement (`text.rs:1531-1532`) and the alias switch above. A page
  refresh triggered by one surface's new asset still clears every other
  surface's recordings. The image pages are shared, so scoping needs a page or
  image identity in the recording rather than removing the bump. Same benchmark
  shape as the interim report: one stable 1,000-node surface, a second surface
  loading 1/10/100 assets. Overlaps the backlog's generation-aware resource
  broker item.

- **S12-PERF-24 — Glyph page publication. Changed.** `glyph_pages.rs:102-162`
  now publishes incremental dirty rectangles rather than the whole used page;
  the remaining retransfer on batch merges is the existing backlog item.
  Reviewer-traced.

- **S12-PERF-31 — A material or primitive change on a surface with a retained
  scroll scope takes the full entry walk and rebuilds the batch index.
  Guard lead-verified; cost unmeasured.** `can_patch_sparse_entries`
  (`display_list/mod.rs:1727-1728`) refuses the sparse path when
  `has_scroll_viewports` and `material != 0 || primitive != 0`. A hover colour
  change on a surface with one scroll owner then walks every node for entries,
  reconciles the whole map and calls `BatchIndex::rebuild`
  (`mod.rs:421-431`, `:750-756`, `batch_index.rs:173-203`), whose summaries
  feed only the diagnostic batch and barrier counts. Neither the code nor the
  log says why the guard exists. Benchmark: release, 2,000 nodes with one
  scroll owner, 200 frames toggling one row's background; update time and the
  `display_entries` frame-work count with and without the guard, damage
  checked against a fresh list. Sharpens backlog S12-PERF-002.

- **S12-PERF-32 — Icon-font glyph masks are keyed by tint, and a cold glyph is
  rasterized twice. Reviewer-traced; unmeasured.** `GlyphCacheKey`
  (`surface/glyph.rs:54-68`) includes `color`, but the raster is an alpha mask
  tinted at draw (`:729`). Each tint of a colour transition is a cache miss
  that queues a worker job (`:618-672`), bumps the consumer's completion
  generation on arrival and so clears that surface's recording cache, for
  pixels identical to the stand-in. A cold glyph is both queued and rasterized
  synchronously (`:744-771`). The file-icon path avoids this with
  `NEUTRAL_RASTER_TINT`. The branch is `#[cfg(not(test))]`, so no test runs it.
  Benchmark: GPU scene path, 20 icon-font icons under a 200 ms colour
  transition; glyph jobs, cache clears, recorded nodes per frame, atlas cells.

- **S12-PERF-33 — `render-target` offscreen producers are cloned, laid out and
  rebuilt on every non-identical update and always force full-surface damage.
  Reviewer-traced; unmeasured.** `display_list/render_sources.rs:90-101,
  156-234`; change detection compares `Arc` pointers that are always new
  (`:248-265`). Shipped feature, no shipped module uses it. Rebuild a producer
  only when a dirty id lies under it.

- Smaller reviewer-traced items, all unmeasured: `text_config` resolves a font
  family on every measure and paint and every caller discards it
  (`surface/text.rs:2179-2207`); idle reclaim cannot release a file's
  last-painted raster because `PAINTED` and the image-page slot LRU hold
  clones (`surface/icon.rs:755-768`, `:1536-1572`), up to 48 MiB after a
  surface hides; a fitting `text-overflow: ellipsis` label re-wraps twice per
  paint (`surface/text.rs:1638-1658`, `painter/text.rs:1218-1255`); mask and
  scroll-fade ramps are rebuilt as new images on every layer pop
  (`painter/backend.rs:3094-3155`); production backdrop scans flatten the
  persistent command sequence (`display_list/sequence.rs:187-189` through
  `paint_commands()`).

- **S12-PERF-34 — First-sight markers in the lens and rim caches count
  against the entry cap and evict real tiles. Source-confirmed; unmeasured;
  CPU raster path only.** `lens_cache::draw` and `rim_cache::draw` insert a
  zero-byte `None` marker for a geometry seen once
  (`backdrop/lens_cache.rs:98-101`, `rim_cache.rs:65-70`), so an animating
  pane does not allocate a tile per frame. `ByteLruCache::insert` evicts by
  entry count as well as by bytes (`ui/elements/src/lru.rs:349-353`; caps 128
  and 64). A pane whose rect, phase or radius changes every frame adds one
  marker per frame, so about two seconds of it push out the tiles of every
  pane that is not being repainted; each of those then runs its lens shader
  directly once and rasterizes its tile again on the paint after. Keep
  markers in their own small set, or do not count zero-byte entries. Measure
  on the CPU path: 150 frames of a moving lens pane beside four static panes
  on another surface, then the tiles rasterized by that surface's next two
  paints.

- Smaller, unmeasured: `prepared_with_budget` holds the `prepared` mutex while
  it blurs a whole output (`backdrop.rs:402-457`); only the paint thread and
  `backdrop_pixel_bytes` take it. `prepare_backdrop_image` reads the whole
  file with no size bound before decoding (`backdrop.rs:149-151`).

## Dead code and redundancy

- **S12-DEAD-31 — Two build-output images are tracked in git and nothing reads
  them. Confirmed.** `git ls-files` lists
  `crates/core/frontend/render/target/phase55-effects/phase55-image-clip.png`
  and `phase55-image-source.png`. The root `.gitignore` ignores only `/target`,
  so a crate-local `target/` is tracked. The tests that once wrote there now
  use a private tempdir (`surface/painter/tests/common.rs:147-160`,
  `write_effect_test_image`); the only remaining reference to the directory is
  a deliberately missing path (`painter/tests/diagnostics.rs:108`,
  `target/phase55-effects/missing.png`). Remove both files and ignore
  crate-local `target/`. No test depends on them; confirm with
  `rg phase55` after removal.

- **S12-DEAD-32 — The optional library adapters have no consumer in the
  workspace. Confirmed.** `Cargo.toml` declares `renderer-taffy`,
  `renderer-parley`, `renderer-accesskit`, `renderer-anyrender`,
  `renderer-vello-encoding` and `renderer-libraries`. Every dependent
  (`presentation`, `shell`, `shell-adapter`, `runtime`) enables at most
  `renderer-gpu`. `parley_adapter.rs` (319 lines), `anyrender_adapter.rs`
  (391) and `accesskit_adapter.rs` (379) therefore compile only in
  feature-flagged test runs. `library_adapters.rs` (106 lines, always
  compiled, re-exported from `lib.rs:41-44`) has no caller outside the crate
  for `renderer_library_statuses`, `renderer_library_rollback_authority` or
  `CURRENT_RENDERER_AUTHORITY`. `proof.rs` (685 lines, always compiled) has one
  external caller, and it is `#[cfg(test)]`
  (`runtime/src/component/shell_component/mod.rs:3463-3474`). Decide per
  adapter: wire it to a consumer, or delete it with its feature and optional
  dependencies. The AccessKit adapter is the exception that needs a product
  decision first (S12-LOGIC-31). Overlaps backlog **S12-DEAD-001** (consolidate
  proof evidence); the feature-enablement evidence is new.

- **S12-DEAD-33 — Test-only and consumer-less code in the production crate.
  Reviewer-traced by repository-wide search.**
  - `RenderObjectTree` (`render_object.rs:47-281`, helpers `:394-501`) is used
    only by tests; production diffing lives in the runtime's retained tree and
    uses `RenderObjectFingerprint` alone, so the display-list tests validate
    against a different dirty producer than the one that ships.
  - No consumer outside this crate's tests: `FramePaintPlan::{nodes,
    transforms, scroll_scopes}`, `FramePaintDamage::{device_rects,
    device_damage_for_buffer}` (documented as "the authoritative device-space
    damage conversion" at `types.rs:389-390`; production uses
    `DeviceDamage::from_logical`), `RetainedDisplayList::{paint_command_kinds,
    filter_layer_regions, update_with_dirty_nodes,
    update_for_retained_generation, update_at_for_retained_generation,
    visual_damage_rects}`, `backdrop_blur_regions`, and the non-session
    `paint_frontend_tree*` entry points (`surface/mod.rs:352-541`).
  - `draw_linear_gradient_command` (`painter/backend.rs:2295-2460`) repeats
    `draw_gradient_command` (`:2466-2592`); the `TextRenderCache` trait
    (`painter/text.rs:42-1018`) forwards about 980 lines for five methods
    called through the generic; five `PaintBackend` default methods
    (`backend.rs:382-479`) are called only from painter tests.
  - The FNV hasher and the colour and background hash helpers exist twice
    (`paint_input.rs:280-438`, `display_list/build.rs:27-93`,
    `signature.rs:317-337`); `paint_input.rs` is the owner.
  - `#[cfg(test)]` helpers with no caller: `signature.rs:175`, `:325`, `:397`,
    `blur.rs:565`. `tests/paint_perf_scenarios.rs:268` exercises no render
    code.
  Removal needs fixture migration and a pixel-equality check for the
  gradient pair.

- **S12-DEAD-34 — Scene-thread API used only by tests. Repository-wide
  search.** `SceneRenderThread::wait_completed` (`scene_thread.rs:421-446`)
  and `shutdown` (`:533-540`) have no caller outside `#[test]` functions (the
  `gpu/scene.rs` tests and an ignored test at
  `presentation/src/wayland_surface/backend/gpu.rs:1125`). Production takes
  outputs with `take_completed` and relies on `Drop`.
  `backdrop/reference.sksl` is a test oracle (`backdrop/tests.rs:5`) and is
  rightly in no production path.

## Logic and core mechanics

- **S12-LOGIC-31 — The spec marks AccessKit integration shipped, but no build
  publishes an accessibility tree. Confirmed.**
  [09 §3](../../../../docs/spec/09-accessibility.md) reads "Status: shipped for
  the covered element families … flow into the platform accessibility tree per
  surface". In the tree: `accesskit` is an optional dependency of
  `mesh-core-render` only; its feature `renderer-accesskit` is enabled by no
  workspace member; no other crate mentions `accesskit`, and neither
  `accesskit_unix` nor an AT-SPI crate appears in any manifest. The adapter's
  own header says so: "This builds real `accesskit::TreeUpdate` values … while
  platform publication remains deferred" (`accesskit_adapter.rs:1-5`). What
  ships is the semantic tree (`mesh-core-elements` `AccessibilityTree`) and its
  consumers in automation IPC; a screen reader sees nothing. Accessibility is
  a platform requirement in `AGENTS.md`, so this is the section's most
  important finding. Either change §3 to state that the role/name/state
  mapping is shipped and platform publication is a target, or build the
  publication path (a per-surface AccessKit adapter fed from the retained
  tree, focus and action routing back into the shell). Test: with the feature
  enabled in the shell build, an AT-SPI client lists a bar's buttons with
  names and can activate one.

- **S12-LOGIC-32 — A sparse command patch keeps a stale scroll-content replay
  index, so a row that moves into a scroll viewport can be left unpainted.
  Lead-verified in source; not executed.** The patched path publishes its
  plan with `let mut plan = (*self.frame_plan).clone();`
  (`display_list/mod.rs:904-928`) and replaces commands and spans, but
  `FramePaintReplay.scroll_content` is an
  `Arc<OnceLock<Vec<ScrollContentScope>>>` (`types.rs:366`) that the clone
  shares; only `refresh_frame_plan` resets it (`mod.rs:1165`). The cache holds
  each entry's content-space bounds, and `skip_offscreen_scroll_content` drops
  an entry whose cached bounds miss the viewport (`mod.rs:1609-1617`).
  `can_patch_sparse_entries` admits local geometry changes under scroll scopes
  (`mod.rs:1722-1726`) and `patch_stable_commands` rebuilds a node inside
  scroll content at its new layout (`sparse.rs:209-216`). After one painted
  frame initialises the cache, a patched frame that moves a row from outside
  the viewport to inside it damages the viewport and then selects against the
  row's old bounds. Scroll frames are patched too, so the stale index lasts
  until a non-patched update. Settings is scroll content and layout changes
  animate by default. The existing "scroll" case of
  `geometry_command_patches_skip_siblings_and_match_full_build`
  (`tests/subtrees.rs:1166`) keeps every item inside the viewport and cannot
  see it. Fix: give the patched plan a fresh `scroll_content` when a replaced
  command is in scroll content, or patch the scope entries by position. Test:
  40 rows, about five visible, paint once, move a row from below the viewport
  into it through a geometry-dirty update, and require the partial repaint to
  equal a fresh full paint; repeat after a scroll-only frame. New.

- **S12-LOGIC-33 — One image decode reserves the whole resource-broker budget,
  and a result nobody takes holds it for the process lifetime. Lead-verified
  constants and retention; not executed.** `IMAGE_DECODE_WORK_BYTES =
  MAX_SOURCE_IMAGE_BYTES` = 64 MiB (`surface/icon.rs:57`, `:441`) equals
  `RESOURCE_BROKER_MAX_BYTES` (`resource_broker.rs:212`). The reservation
  travels with the result into `ImageDecodeQueue.ready`
  (`icon.rs:471-474`, `(image, result._budget)`) and is released only when a
  painter takes that exact `(path, freshness)` key. Production code never
  prunes that map; the icon raster queue does (`:585`). A decode whose node
  was removed, hidden, culled or re-pointed therefore pins the budget, after
  which every later job is refused: icons and glyphs fall back to synchronous
  work on the paint thread and CSS `url()` images, which have no synchronous
  path and ignore the refusal (`:904`, `let _ = schedule_image_decode_job(key)`),
  never load. Even without a leak, one decode in flight rejects every other
  resource job. Fix: reserve the decoded size, release on publication, prune
  `ready` by fingerprint and age, and subscribe refused decodes for retry.
  Test on the production path: schedule a decode, drop the node, assert a
  later job is admitted; two consumers each painting a different `url()` in
  one turn must both settle. New; adjacent to the resource-broker backlog
  item.

- **S12-LOGIC-34 — A file icon or image whose raster or decode fails paints
  blank and resubmits a job on every paint. Lead-verified.**
  `drain_icon_raster_jobs` logs "raster job produced no pixels" and
  `continue`s with no failure memo and no notify (`icon.rs:603-606`);
  `drain_image_decode_jobs` does the same for a failed decode (`:464-469`).
  The next paint schedules the same job and returns `Pending`, so the
  missing-icon marker is never drawn; under `cfg(test)` the synchronous path
  maps failure to `Unavailable`, so tests assert behaviour production lacks.
  The icon resolution queue already has a `missing` set for this
  (`:210-213`). Fix: a bounded per-key failure memo. Test: a corrupt SVG
  `src` in `tests/production_icon.rs` paints the marker after one job and
  leaves no job pending across 32 further paints. New.

- **S12-LOGIC-35 — Tooltip and key-hint text clips are built as (left, top,
  right, bottom) and consumed as (x, y, width, height). Tooltip site
  lead-verified; visual effect not reproduced.**
  `render_tooltip_clipped_in_session` builds
  `(x, y, x + width, y + height)` (`painter/text.rs:1459-1464`; key hints at
  `:1702-1707`), and `render_on_canvas` reads
  `let (clip_x, clip_y, clip_w, clip_h) = clip` into `Rect::from_xywh`
  (`surface/text.rs:753-754`). Every other caller passes `clip_to_tuple`
  (`painter/geometry.rs:9-12`). The clip is too large by `x` to the right and
  `y` downward, so a partial repaint of an inline tooltip can blend glyphs
  again over pixels outside the damage that were not cleared. Fix: pass
  `clip_to_tuple(text_clip)`. Test: repaint a tooltip twice through a clip
  over its left half; every pixel outside the clip stays byte-identical. New.

- **S12-LOGIC-36 — Scroll-only frames leave the owner's scrollbar-salted entry
  stale, and debug builds empty the entry map. Reviewer-traced.** Entry
  signatures include `scrollbar_salt` (`display_list/build.rs:260-262`), but a
  scroll-only frame never writes the owner's new signature
  (`mod.rs:605-609`), so the next full reconcile damages the owner's whole
  box; this contradicts the December log's "scroll-only frames do not
  reconcile entries" only for the frame after. Separately
  `patch_sparse_entries = sparse_inputs_valid && (!cfg!(debug_assertions) ||
  cfg!(test))` (`mod.rs:403`) makes non-test debug builds replace the entry
  map with an empty one on a scroll-only frame (`:773-780`), so dependent
  crates' debug test suites run a different damage model than release. Test:
  scroll an owner, change a sibling's background, expect only the sibling
  damaged; force the non-sparse mode and expect `entries_total` unchanged.

- **S12-LOGIC-37 — Text and input origins are clamped to zero.
  Reviewer-traced; no pixel reproduction.** `(x + inset).max(0) as u32`
  (`painter/text.rs:1184`, `:1906`, `painter/widgets.rs:95-102`): text in a
  box translated partly past the left or top edge stays pinned at the surface
  edge instead of moving with its box. Carry signed origins into
  `render_on_canvas`, which already converts to `i32`.

- Low, reviewer-traced: the process-wide ellipsis cache key omits the font
  alias set (`painter/text.rs:1101-1122`), so two modules with different
  overrides for one family token can share a truncated string; text-path
  `fill-rule` and `path-fill` are read by `ShapePath::for_text` but not hashed
  for `<text>` (`paint_input.rs:170`), unconfirmed whether they can reach a
  text node.

- **S12-LOGIC-38 — Dropping a scene worker joins its thread with no bound, on
  the shell thread. Source-traced; it needs a driver call that never returns
  and was not reproduced.** `impl Drop for SceneRenderThread` closes the queue
  and calls `worker.join()` (`scene_thread.rs:542-549`); `close` cannot
  interrupt a render in progress. The stall policy keeps a stalled worker
  instead of dropping it
  (`presentation/src/wayland_surface/backend/gpu.rs:395-422`, `paused`), but
  two paths still drop the last reference on the shell thread: after a device
  fault each canvas releases the old worker when the new one adopts it or
  when it retires (`gpu.rs:153-162`), and shutdown drops the presenter. A
  worker blocked in EGL or Ganesh then blocks the shell for good: a frozen
  UI after a device fault, or a `mesh-shell` that does not exit on a shutdown
  request. Startup has the same shape, where the first canvas request joins
  the initialization thread (`gpu.rs:264-272`). Hand the join to a helper
  thread with a deadline and log a worker that does not exit. Test: a
  renderer whose `render` blocks on a channel; dropping the last handle must
  return within the deadline. New.

Interim findings re-verified as fixed:

| Interim ID | Status | Evidence |
| --- | --- | --- |
| S12-LOGIC-21 shape geometry missing from the paint fingerprint | Fixed | `paint_input.rs:157-169` hashes `Type, Start, End, Inner, Points, D, FillRule, PathFill, ViewBox, ClipChildren, Values, Min` and the gap; these are the attributes `elements/src/shape.rs:90-286` reads |
| S12-LOGIC-22 preclip bounds ignore fixed descendants | Fixed | `display_list/build.rs:1055-1085`: `subtree_bounds_reach_clip` routes each child through `child_paint_space`, which gives a `position: fixed` child the root transform, the viewport clip and its own bounds union |
| S12-LOGIC-23 unbounded painter diagnostics | Fixed | `surface/painter.rs:352-363`: a `VecDeque` capped at `MAX_PAINTER_DIAGNOSTICS`, with an equal entry moved to the back instead of duplicated |
| S12-LOGIC-24 masked selection uses source byte offsets | Fixed | `surface/painter/widgets.rs:99-103` maps both ends through `input_display_offset`; preedit is suppressed for masked text (`:74-76`) |
| S12-LOGIC-25 oversized backdrop retained past its budget | Fixed | `surface/backdrop.rs:447`: `if image_bytes > budget` skips retention |
| S12-PERF-23 external-resource SVG re-rasterized every paint | Fixed | Linked variants are cached with their link fingerprints and revalidated (`surface/icon.rs:1000-1064`); `tests/production_icon.rs::linked_svg_reuses_ready_pixels_until_the_image_changes` asserts no resubmitted job over 32 paints (reviewer-traced) |

## Existing backlog or audit overlap

S12-PERF-21 and S12-PERF-24 overlap the resource-broker and glyph-page backlog
items. S12-DEAD-32 extends backlog S12-DEAD-001. The
[2026-11-21 correctness sweep](../../2026-11-21-correctness-sweep/README.md)
still lists "paint culling consults the owner's visual clip after subtree
preclipping; an offscreen owner can omit a visible descendant" as an
additional finding; the fixed-descendant half is fixed (table above), the
owner-clip half was not re-checked here. Nothing in this report repeats a
rejected experiment.

## Refuted suspicions

- `SceneNodeCache::get` does not reuse a recording across a content change: a
  different `Arc` must pass `paints_like_translated`
  (`node_cache.rs:43-64`), which compares layout, content, style, scrollbars
  and module and refuses any node whose pixels depend on position (scroll
  content, materials, filters, backdrop reads, affine paint).
- The recording cache is bounded by entries and by bytes including pinned
  images, counted once per shared image (`node_cache.rs:178-216`).
- A node whose only ordinary bounds are absent is never preclipped:
  `should_preclip_child_subtree_with_transform` requires `bounds.is_some()`
  (`build.rs:1049-1050`).

Second pass, GPU slice:

- The scene worker's `expect`s hold. `ready` holds a surface at most once, a
  live queued surface always has a pending frame (`submit`, `retry_failed`
  and `remove_surface` are the only writers; `scene_thread.rs:300-327`,
  `:348-355`, `:394-400`), and only the worker removes map entries
  (`:570-575`). Renders run outside the mutex, so a panicking renderer closes
  the queue through `WorkerExit` without poisoning it (`:214-239`).
- `GpuSceneRenderer::retry` cannot find its surface missing: only
  `BuffersBusy` is retryable, it is raised after the state exists
  (`gpu/scene.rs:552-554`), and a newer submission or a removal invalidates
  the parked retry first (`scene_thread.rs:386-393`).
- A stale release cannot unlock a reused export slot. Each export installs a
  fresh lease (`gpu/scene.rs:573`), `release` is a compare-exchange from
  `COMPOSITOR_OWNED`, and retired slots are dropped before a slot is chosen
  (`:484`, `:545`). An idle target is cleared and redrawn in full before
  reuse (`:406-414`, `:441-442`).
- A reallocation releases its byte reservation before reserving again
  (`gpu/scene.rs:404-416`); failed allocations drop theirs.
- `BlurCache` accounting cannot empty the queue under the eviction loop:
  `metrics.bytes` changes only with an entry's insertion or removal, and a
  request over `SURFACE_BYTES` returns before the loop
  (`blur_cache.rs:115-117`, `:176-179`). Row slices use the subset pixmap's
  own row bytes (`:136`, `:206-214`).
- A tiled background is one picture-shader draw, not a loop over tiles, so a
  tiny `background-size` cannot hang the painter
  (`painter/backend.rs:2666-2715`).
- The lens shaders divide by `depth` and raise to `curve`, but the live and
  raster lens paths run only when `refraction_reach() > 0`, which requires
  `refract_depth > 0` (`ui/elements/src/style/types.rs:2686-2689`,
  `painter/backend.rs:2009`), and `refract_curve` is one of two constants
  (`ui/elements/src/style/parse.rs:1076-1077`).
- GL objects are deleted on the thread that owns their context: targets live
  in the renderer, which the worker thread owns and whose fields drop the
  targets before the context (`gpu/scene.rs:211-216`). Outputs carry
  descriptors and a lease only.
- A crossfade from a GPU scene replays the old picture inside the mix layer,
  so its backdrop reads see the old frame's own content
  (`crossfade.rs:38-59`).

## Tests and benchmarks needed

Correctness regressions, in order: the moved-row scroll selection case
(S12-LOGIC-32), the abandoned-decode and two-consumer cases (S12-LOGIC-33),
the corrupt-file marker case (S12-LOGIC-34), the tooltip partial-repaint
byte-equality case (S12-LOGIC-35), the scroll-then-sibling damage case
(S12-LOGIC-36). Benchmarks in release with repeated samples: recording reuse
across two surfaces (S12-PERF-21/22), the hover toggle on a scroll surface
(S12-PERF-31), the icon-font colour transition (S12-PERF-32). The AT-SPI
smoke test if publication is built (S12-LOGIC-31). None ran; no speedup is
claimed.

Second pass: a blocked renderer and a bounded drop (S12-LOGIC-38); marker
eviction on the CPU path (S12-PERF-34). None ran.

## File coverage

Read in full by a reviewer, all three layers:

- Slice A: `Cargo.toml`, `README.md`, `src/lib.rs`, `src/paint_input.rs`,
  `paint_context.rs`, `device_damage.rs`, `fractional_scale.rs`, `proof.rs`,
  `render_object.rs`; every production file of `src/display_list/`
  (`mod`, `types`, `build`, `sparse`, `spans`, `subtree`, `sequence`,
  `scroll`, `coverage`, `batch_index`, `signature`, `paint_node`,
  `scroll_shift`, `render_sources`, `blur`); `display_list/tests/{mod,common,
  paint_geometry,payloads}.rs`; `tests/paint_perf_scenarios.rs`.
- Slice B: `src/surface/{mod,buffer,canvas,profiling,debug_overlay,painter,
  text,glyph,glyph_pages,icon,image_pages,resource_broker}.rs`,
  `surface/painter/{backend,tree,text,widgets,geometry,rounded,material}.rs`,
  `surface/painter/rounded/large.{rs,sksl}`, `tests/production_icon.rs`.

Partial: `display_list/tests/signatures.rs` (1-380 of 404),
`tests/subtrees.rs` (about 500 of 1,727 lines), `tests/damage.rs` (1-110 of
1,716); `prepared_scene.rs` (1-80), `prepared_scene/node_cache.rs` (1-232),
`accesskit_adapter.rs` (1-60), `surface/painter/tests/common.rs` (147-160),
`surface/backdrop.rs` (searched).

Second pass (audit-d), production code read in full: `scene_thread.rs`
(1-621), `gpu.rs` (1-857), `gpu/scene.rs` (1-900; later tests by name only),
`gpu/upload_probe.rs` (1-60, test-only), `surface/backdrop.rs` (1-1131),
`backdrop/lens_cache.rs`, `backdrop/live.rs`, `backdrop/rim_cache.rs`, the
shaders `optics`, `bezel`, `lens`, `rim`, `grain` and `corners` (`.sksl`),
`surface/blur_cache.rs`, `surface/crossfade.rs` with its tests,
`surface/painter/background_tiling.rs` with its tests, and the tiling caller
`painter/backend.rs` 2600-2740.

Unread at `6d8a638ce`: `display_list/tests/entries.rs`; `gpu/tests.rs`,
`scene_thread/tests.rs`, `backdrop/tests.rs` and its oracle
`backdrop/reference.sksl`; `prepared_scene/retained_tests.rs`,
`shape_geometry.rs`, `anyrender_adapter.rs`, `parley_adapter.rs`,
`library_adapters.rs`, and the whole `surface/painter/tests/` suite.
`prepared_scene.rs` and `prepared_scene/node_cache.rs` stay partial as listed
above.

The 22 files missing from the inventory are: `README.md`, `shape_geometry.rs`,
`display_list/render_sources.rs`, `display_list/tests/paint_geometry.rs`,
`surface/blur_cache.rs`, `surface/crossfade.rs`,
`surface/backdrop/{lens_cache,live,rim_cache}.rs`, the seven
`surface/backdrop/*.sksl` files, `surface/painter/{background_tiling,material}.rs`,
`surface/painter/rounded/large.{rs,sksl}` and
`surface/painter/tests/skia/{background_tiling,mask}.rs`.

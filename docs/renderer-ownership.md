# Renderer Ownership

This document records current source ownership. Historical renderer adoption
research and migration gates are retained in
[`.planning/log/renderer-migration-2026-05-23.md`](../.planning/log/renderer-migration-2026-05-23.md).

## Authoritative boundaries

| Boundary | Source | Responsibility |
| --- | --- | --- |
| Component parser | `crates/core/ui/component/` | Parses `.mesh` template, script, and style blocks |
| Frontend compiler | `crates/core/frontend/compiler/` | Resolves imports and builds runtime widget trees |
| Element/style/layout model | `crates/core/ui/elements/` | Owns `WidgetNode`, computed style, retained Taffy layout, and semantic state |
| Runtime identity | `crates/core/frontend/runtime/src/component/runtime_tree/` | Preserves node identity and dirty categories across updates |
| Render objects and display list | `crates/core/frontend/render/src/render_object.rs` and `display_list.rs` | Synchronizes retained paint data, ordering, selection, and damage |
| Painter contract | `crates/core/frontend/render/src/surface/painter.rs` | Lowers backend-neutral commands and records diagnostics/profiling |
| Skia backend | `crates/core/frontend/render/src/surface/painter/backend.rs` | Executes low-level raster, path, image, gradient, layer, and effect operations |
| Presentation | `crates/core/presentation/` | Owns presented buffers and normalized surface input |
| Wayland | `crates/core/platform/wayland/` and presentation Wayland modules | Owns compositor protocol integration and surface commits |

Each render engine retains its 128 most recently reported distinct painter
diagnostics. Repeated reports refresh recency, and older entries expire as new
ones arrive.

## Scene preparation and handoff

The UI thread resolves an explicit per-frame `PaintContext` and prepares a
complete Skia recording through `PixelCanvasSession`. `PreparedScene` pins the
immutable picture and its raster images, icon variants, glyph pages, shaders,
backdrop and tooltip inputs. Text shaping uses the same UI font database as
layout; the worker receives prepared glyph images and never reopens font or
icon files or consults the live resource registry. This avoids copying the
entire installed font catalog into each scene. `FrozenFontDatabase` remains
available for consumers that need owned font sources rather than prepared glyphs.

Each scene canvas retains node pictures by immutable `DisplayPaintNode` identity,
scale, effective clip and fallback module. Unchanged nodes contribute picture
references to the complete scene without repeating drawing/resource preparation.
Recorded drawables freeze their records at scene finalization, retaining small
node drawings instead of allowing Skia to inline them into the parent recording.
The cache admits at most 4,096 nodes and 16 MiB of picture storage plus uniquely
counted raster images (charged at four bytes per pixel); insertion evicts oldest
entries. Scale, clip and owner changes miss the cache. A node whose new
payload differs only in position (a box a layout animation moves) keeps its
recording when its device size and its clip relative to its own origin are
unchanged; the scene replays it under the whole-pixel translation. Nodes that
read their surface position (affine paint, scroll content, backdrops,
materials, filters, render sources) record again. Resource revisions,
newly published asset pages and font database/alias changes invalidate its
entries. Each parent or promoted surface tracks the asynchronous requests made
while it paints. Its cache admits recordings when those requests have settled,
and completion invalidates that target's recordings.

Promoted buffer bounds clip descendant visual extents at overflow viewports,
keeping scroll offsets from changing the popup reserve. Outer shadows remain
included, and fixed descendants keep their surface coordinate space.

Named icon paint uses nonblocking cached/prepared resolution. Cold semantic
lookups run on the bounded resource worker over shared immutable binding maps;
results enter the live cache only while registry generation and resource
revision still match. XDG query caches also include the captured icon-directory
roots, so separate catalogs cannot reuse each other's results. Pending icons
paint nothing, then notify their consumers when either a real target or the
terminal missing fallback is ready. Queue-pressure retries keep consumer
subscriptions; the no-worker/no-completion path retains synchronous fallback.
Prepared font bytes remain owned by bindings; result-cache limits charge the
cached target metadata rather than charging shared font data once per glyph.
Icon-pack fonts are private read-only mappings of the validated file, so only
the pages glyph rasterization touches become resident. A mapping keeps the
inode it opened when the file is replaced by rename; re-preparation of the
unchanged file (same device, inode, size, mtime and ctime) keeps the live
mapping.

Icon content applies its resolved node clip to file, glyph and fallback drawing,
including when hovered transforms move a scroll subtree onto the affine path.

Scroll scopes retain source-over opacity groups with their content and
select each group as a complete replay span. CPU pixel shifting also requires a
stationary backdrop that is uniform along the displacement. The scroll owner's
own opacity or mask group may shift; a mask's partial bands across the motion
are replayed with the rows their old pixels moved into. The full viewport
stays in presentation damage while replay can cover only exposed strips and
anchored edges.

Layer scopes, backdrop reads/refraction, scroll scopes and scroll-content nodes
are prepared live. Tooltip paint remains outside the node cache. Complete-scene
composition still visits command references; newly prepared node operations
scale with changed retained payloads within the cache budget, rather than the
whole scene. Submitted scenes own their pictures and images independently of
cache eviction, resource changes and canvas retirement. `preparation_metrics()`
separates recorded nodes/operations, reused nodes and live commands.

`render::scene_thread` admits at most 64 surface incarnations in production,
with one pending scene and one completed output per surface and one active
render. Commits coalesce, and only current outputs may be attached. Missing
presentation acknowledgement, skipped commits, extent/scale/resource changes
and new targets force full replay. Removed canvas incarnations retire on the
worker. Queue waits use a condition variable.

## GPU and presentation ownership

`render::gpu::scene` creates, uses and destroys EGL, Ganesh, retained surface
pixels and exported dmabuf textures on the render thread, on the compositor's
DRM device. A shared 512 MiB admission budget bounds those targets; each surface
has at most three export slots. Partial frames replay the complete immutable
picture under disjoint device damage clips. Each export slot accumulates damage
while unavailable, then receives the corresponding copy from retained pixels.

Scene recordings also carry their deduplicated raster-image identities. The
worker retains up to 2,048 identities / 64 MiB (conservatively charged at four
bytes per pixel) and gives Ganesh that much cache headroom above admitted target
bytes. Ganesh owns the actual upload cache and evicts under pressure; textures
are reused by immutable image identity rather than recreated each frame.

On the scene path, icons, icon-font masks and images up to 128×128 pixels share
1024-wide RGBA or A8 atlas pages. The atlas uses the existing bounded glyph-page
allocator (two color pages and four mask pages) and a 16 MiB source-identity
cache. Pages refresh once at the next scene boundary; new cells use their own
image until that snapshot exists. Glyphs and assets publish updated rectangles with a gutter.
The allocator merges older batches of comparable size to bound the number of
texture identities. Current snapshot areas together fit within one backing
page. Each draw uses the cell’s source rectangle within its own snapshot. Full atlases keep existing cells and draw overflow assets from their
own images. Growth and resource-revision resets leave submitted snapshots immutable. Larger images retain dedicated image identities. CPU paint keeps its
original raster images; text retains its existing glyph pages.

Pixel-aligned GPU rounded fills can share an immutable alpha mask across
colors and box sizes. The mask contains the software painter’s four corner
coverages and a stretchable interior. Scene recording pins it for playback.
Fractionally positioned shapes retain their phase-specific coverage.
Axis-aligned rounded overflow clips use a shared A8 mask at the canvas scale.
Large clips stretch straight interior spans to keep the mask bounded. Rotated
ordinary clips retain their vector mask so the rotated silhouette stays sharp.

Only duplicated dmabuf descriptors, dimensions, damage and a release lease cross
to Wayland. Presentation checks the format/modifier before import, attaches the
buffer and acknowledges its scene only after a successful commit. A
`wl_buffer.release` returns its lease; dropping an output never calls GL. Leases
carry independent identities, so an old release cannot unlock a reused texture.
The worker can retain four idle allocation sizes within 32 MiB. Only released
export textures enter that pool. Reassignment clears the retained canvas and
export padding, and the first frame replays in full. An active allocation can
reclaim the idle budget. Wayland keeps up to four idle imports of at most
8 MiB each, matched by exported texture identity across surface lifetimes.
When all scene export slots are leased, the worker retains that commit's
immutable frame and raster target. Presentation waits for a native dmabuf
release and retries export/copy with the same damage, without another scene
recording or raster. The frame stays in flight; the shell receives no failed
completion for this transient condition. Parked frames and completed children
waiting for their parent do not consume the worker timeout. Newer submissions,
removal and shutdown discard stale retries; other surfaces remain runnable.
GPU faults follow the policy in [GPU fault recovery](#gpu-fault-recovery). The CLI enables
GPU presentation by default when compositor device feedback and export support
are available; `MESH_RENDER_GPU=0` selects SHM. Before it starts any thread,
`mesh-shell start` asks the compositor for its main device over a short-lived
Wayland connection and sets `__EGL_VENDOR_LIBRARY_FILENAMES` to that driver's
glvnd vendor (NVIDIA's for `nvidia`, Mesa's otherwise), so EGL device enumeration
does not open or wake another GPU; a user-set vendor variable wins. Debug overlays and the dev-window
backend use CPU pixels. Hyprland presentation has been checked live with the AMD
780M as the main device; NVIDIA export and offscreen rendering are tested, but
NVIDIA as compositor main device and other compositor imports remain live checks.

CPU frames split the same way across surfaces. When two or more components want
to render, each parent `RasterCanvas` records its damage-clipped paint into a
Skia picture during the serial, VM-bound pass; the shell then replays every
surface's pictures into its own `PixelBuffer` on the rayon pool before any
present. Pictures pin their resources, so replay needs no painter thread-locals.
Any pixel read — scroll shifts, debug overlays, the SHM copy — replays pending
pictures first. Child popup surfaces still paint and present inside reconcile,
and the SHM copy stays on the shell thread.

A ready child target can advance its component VM and paint even while its
parent waits for a compositor frame callback or buffer release. Each target
retains its own presentation backpressure and pending damage.

Presentation does not wait for the worker. `present_with_damage` submits the
immutable scene and returns `PresentStatus::Submitted`; the surface then reports
`surface_waiting_for_buffer_release`, so the shell skips it while its frame is
in flight but keeps running scripts, layout and other surfaces. The worker
signals an eventfd that `wait_for_events` polls beside the Wayland connection
and the shell wake. On that wake the backend takes the published output (whose
fence the worker already waited on), imports the descriptors, attaches and
commits, and only then acknowledges the scene. Frames commit in submission
order, and a popup never commits before a parent whose frame is still pending.
A frame that does not reach the compositor (superseded or removed canvas,
recreated compositor object, hidden surface, busy buffers, GPU error) is
reported through `take_scene_completions`; the shell repaints the whole surface.
The worker sleeps when idle. Scroll layer caching and blur caches remain
follow-ups in the backlog.

## GPU fault recovery

A runtime fault never disables the GPU path on its own. `GpuHealth`
(`presentation/src/wayland_surface/backend/gpu_health.rs`) classifies it:

| Fault | Examples | Response |
| --- | --- | --- |
| Stall | the worker finished no render for two seconds while frames were queued | Suspend; the same worker and context resume once it is idle again |
| Frame | byte budget exhausted, target allocation failed, surface capacity, incomplete recording | The first one repaints that frame on the GPU; a repeat suspends and resumes the same worker |
| Device | EGL or Ganesh error, dmabuf export or descriptor failure, compositor rejects the format, worker exited | Suspend; a new worker and context start off the UI thread |

The stall clock restarts whenever the worker finishes any render, so a frame
queued behind other surfaces on a loaded machine is not a stall. While
suspended, surfaces paint on the CPU; every frame in flight is reported
unpresented and repaints in full. The retry waits 1 s, doubling per fault up
to 30 s, and happens on the next paint or render-path query after that. Sixty
fault-free seconds on the GPU clear the count. Only frame and device faults
count toward giving up: once four of them have suspended the path without such
a healthy period, the next disables the GPU path for the session and logs `GPU disabled for this session` at error
level with the last reason. Stalls back off but never disable. A canvas that
outlives a replaced worker is adopted by the new one on its next submission
and replays in full. A startup gate that fails still selects CPU/SHM for the
session.

`MESH_GPU_INJECT_FAULT=stall:<render>:<ms>` or `error:<render>` plants one
fault in the first scene worker of the process (renders count from 1), for
recovery tests.

## Render path selection

The first canvas request resolves the render path once and logs one `render path:`
line at info level naming the active path and why. GPU needs a compositor with
`zwp_linux_dmabuf_v1` v4 feedback naming a main device, an EGL/Ganesh context and
dmabuf export on that device, and a format/modifier the compositor imports; any
failed gate selects CPU/SHM with the reason (also `MESH_RENDER_GPU=0`). A GPU
fault at runtime logs `GPU suspended (<reason>); retrying in <n>s` at warn level
and `render path: GPU (...), resumed after: <reason>` (or `restarted after`) when
the path returns. `PresentationEngine::render_path` returns the current text and
`render_path_report` the state, reason, retry delay and fault history; the
running shell answers both through `mesh-shell debug render-path`
([11 §4.2](spec/11-automation-ipc.md)).

## Adapter boundaries

`library_adapters.rs`, `parley_adapter.rs`, `anyrender_adapter.rs`, and proof
snapshots are internal integration seams. They may change without modifying
`.mesh` authoring contracts.

`accesskit_adapter.rs` is shipped: it converts a surface's frame snapshot into
AccessKit nodes and keeps the mirror that makes updates incremental. It does no
I/O. The AT-SPI adapter that puts those nodes on the bus lives in
`mesh-core-presentation` (`accessibility.rs`), and the shell decides which
surfaces are published and routes actions
([09 §3](spec/09-accessibility.md#3-accesskit-integration)).

## Replacement rule

A replacement renderer or adapter must preserve or deliberately replace:

- stable retained identity;
- typed invalidation and damage;
- layout and text-selection behavior;
- backend-neutral display-list semantics;
- diagnostics and profiling;
- input and accessibility mappings;
- Wayland presentation ownership.

Backend-specific types must not leak into element style, display-list, module,
or public author APIs. The stable author contract is documented in
[the renderer contract](frontend/renderer-contract.md).

# Architecture

## System overview

MESH is a modular Wayland shell runtime. A root module graph selects frontend
and backend modules; frontend `.mesh` files compile into component trees;
Luau runs component and service code. Frontend components can also run
synchronous JavaScript or erasable TypeScript. Typed interfaces connect consumers
to providers, and the shell maps retained UI state to Wayland surfaces. The architecture follows a microkernel-like policy boundary without
turning MESH into a process or privilege supervisor.

## Current runtime flow

```text
config/module.json + optional active profile
        │
        ▼
module discovery and installed graph
        │
        ├──► resolved service catalog ──► selected backend providers
        │                                  │
        ▼                                  ▼
frontend entrypoints ──► .mesh compiler ──► Luau service proxies
        │
        ▼
component/runtime tree
        │
        ├──► style and Taffy layout
        ├──► retained render data and Skia paint (GPU or CPU)
        ├──► input, focus, gestures, and accessibility
        └──► diagnostics and profiling
        │
        ▼
presentation layer ──► Wayland surfaces (dmabuf or SHM buffers)
```

The component host lives in `mesh-core-frontend-runtime`, with component-only
fixtures and shipped-module tests alongside it. Shell owns orchestration, live
presentation and service authorities; its integration tests exercise those
boundaries through the host contracts. The optional `test-support` feature
provides isolated component fixtures without exposing component state fields.

The CLI creates `mesh_core_shell::Shell`. The shell discovers modules, loads
the installed graph, registers interface contracts and providers, compiles
frontend roots, executes service/component Luau, renders surfaces, and handles
Wayland events. Declared-icon diagnostics and the resource explanation's icon
resolutions stay off that path: mount checks run on a background thread once
every visible surface has painted, and the explanation resolves on first request.
Resolving a configured profile at startup loads the installed graph once and
hands it to the first discovery; the wallpaper decodes on a thread meanwhile,
and the first render waits for it.

Shell tree builds defer layout until runtime annotation and the final cascade
are applied. Overflow then uses that geometry. Component memo entries preserve
pre-animation styles and semantic projections while retaining original authored
inputs. Rebuilding at a new size reuses unchanged embedded trees and lays
them out again. Subtrees that include modules with `@container` rules or
height-dependent error cards keep the exact size in their memo key.
Projected content also keeps the size when a projecting ancestor could
supply responsive rules. Previews continue to produce a complete laid-out tree.

GPU frames compose a complete immutable Skia scene on the UI thread with pinned
raster resources and explicit frame paint settings. Each surface reuses bounded
node recordings by retained payload identity, scale, clip, module and font aliases; effects and
scroll scopes remain live. Resource completions, asset-page publication and font/resource changes
invalidate recordings, while submitted scenes retain their original resources. A bounded worker owns EGL,
retained targets and fenced dmabuf exports; Wayland receives only descriptors
and release leases. That worker initializes EGL as soon as the compositor's
dmabuf feedback arrives, overlapping module loading instead of the first paint. Presentation submits the scene and commits it when the worker
publishes, so scripts and layout overlap GPU raster; the surface is gated until then, while
partial damage, compositor backpressure and SHM fallback remain authoritative.
A GPU fault at runtime suspends the path and retries it with backoff, restarting
the worker after a device error; only repeated device or allocation failures
disable it for the session. Dropping a worker waits at most 250 ms for it; one
stuck in the driver is left behind with a warning.
Presentation drops submitted scenes when the role, resolved logical extent, or
scale changes before import or a buffer retry.
Preferred-scale changes schedule a full paint and present for the affected
visible surface as soon as it can accept a frame, even while its component is idle.
CPU frames with several painting surfaces record their paint serially and
rasterize the recordings in parallel before presenting.
See [renderer ownership](../renderer-ownership.md).

Interaction restyles and animation ticks preserve the surface's retained pixels;
the display-list diff selects damage. Paint-only hover rules reuse layout, while
layout declarations and custom variables conservatively request geometry work.
Geometry-preserving animation-only frames sample registered nodes through the
immutable frame snapshot's child paths. Their coalesced change classes select
retained updates without a clean-tree geometry scan. Interaction frames over
reused geometry project only the nodes whose annotation inputs changed and
restyle their state-changed nodes through the same paths; only inherited values
reach other nodes, and descendant and child combinator matches travel as one of
them. The exact restyled set
drives semantics and retained updates. Fixed-shape keyed native lists validate ordered keys and refresh only changed
items' captured binding locals and handlers. A keyed list whose items hold
keyed loops of their own leaves unchanged items in place and patches a changed
item when its inner loops, whose iterables and keys read only loop variables,
keep their key sequences: every inner iteration's locals are rebound from the
new item; an inner key change rebuilds. Each iteration shares its immutable
locals across its bindings. A list read directly from a script member
takes its changed items from the state sync, which records which array items differ
when it stores the member, so only those items are compared and key-checked. Their property writes feed the same frame dirty
set and restyle targets, including writes made by hover handlers. Inherited-value
changes alone propagate beyond those targets. Recorded one-way child prop
bindings update mounted components in tree order and patch dependent bindings
and inherited CSS props. A composition with no potential CSS prop readers
omits the inherited declarations. Callback and live-reference writes in
neighboring instances join the same patch batch. Structural child changes
queue a subtree refresh at paint and conservatively rebuild finalized indexes.
Content written between an imported component's tags is built when the child's
`<slot>` outlet is reached, with the parent's state, instance key, module id and
style rules, so its bindings, handlers and keyed lists stay the parent's and are
patched by the same path wherever they sit. A component memo entry for an
instance that holds such content is also keyed by the parent's runtime-subtree
generation and by the parent's last rebuild. A changed prop patches that instance in place;
when a prop drives its structure, its parent is rebuilt with it. Binding writes stage only their target nodes, then commit parents before children
after all expressions succeed; failure leaves the live tree untouched without
sharing its whole child vectors for rollback. Animation diagnostics are collected
by the same style resolution, not by a second one. Structural list changes retain the rebuild
path. Finalization unmounts keyed children absent from the new tree and
drops their runtime, memo and interned identity. Retained layout uses Taffy's public low-level traits over a generational
arena. Layout writes record exact before/after changes, including clean siblings
moved by flex distribution, wrapping or alignment. Sparse projection follows
those producer deltas and dirty input paths; it does not scan a changed parent's
unchanged children. Retained child-union indexes preserve fit extents when a
child shrinks. Origin, rounding-origin, padding and visibility changes propagate
through affected subtrees; large delta sets use the full traversal. Write-back
rounds projected nodes exactly as Taffy would, without its whole-tree rounding
pass. Overflow keeps exact per-child propagated bounds and updates ancestor
unions by index, including scroll clamping. Structural changes or missing history
rebuild these indexes through full annotation. Text-only leaf patches first remeasure the bounded set of
intrinsic width constraints used by retained layout. When every result and the
layout style are unchanged, they retain Taffy geometry and report no geometry
changes. Changed measurements, incomplete probe history, resizing and text
resource revisions use layout. Full layout passes report geometry changes and
update their projection during the same bottom-up write, including fit extents
and visibility. Stable frames synchronize producer-reported nodes and subtrees
through snapshot paths, including scroll metadata and sampled style writes;
retained fingerprint discovery is test-only. Rebuilds and mismatched topology
reconcile the full retained tree before publishing the frame.
Retained restyles sample the exact restyled and registered animation nodes;
previous transition values come from immutable frame records. Child lifecycle
markers retain and restore their base classes, including when bindings write
before paint. Every node under an entering or exiting child carries the marker
and has its rules checked, but only nodes whose style changes, and descendants
that declare keyframes, reach layout, semantics and paint.
Child enter/exit transitions leave covered binding writes on the
patch path, so timer ticks do not rebuild the owning surface. A shape-stable
service update that misses binding coverage may still reuse clean authored
branches during child lifecycle. Reuse strips prior lifecycle markers before
rebuild finalization captures the authored classes; retained synchronization
remains conservative on these fallback frames. Display ancestors use retained paths, walking a shared path
prefix once. Stable text, semantic and local geometry changes replace
ordinary node commands through a bounded persistent command tree, without
rebuilding sibling lists, and re-collect only their own display entries.
Dirty paths retain their cumulative affine transforms, overflow clips and
scroll-content coordinate spaces. Topology-stable node and scrollbar commands
are replaced beneath compositing/filter layers and clip/scale/scroll ancestors;
layer clips, damage coverage and filter regions are repaired from retained child
bounds. Scroll content keeps viewport-anchored entry damage. Overflow-metric
changes and retained scroll offsets patch the existing owner, scrollbar and
scroll-scope commands while preserving content snapshots. An owner without a
retained scope damages its own box whenever its scroll metrics change, so the
old scrollbar thumb is repainted. Scope topology changes, moved viewports and boxes that change a
descendant's clip or transform keep the conservative rebuild. Persistent child
coverage indexes repair shrinking ancestor unions along changed branches without
scanning siblings. Replay spans use persistent branches in command order,
including trailing scrollbar spans. Repairs find owner ranges through retained
command positions and copy only touched leaves. Ancestor rebuilds offset and
share clean child branches, and immutable frame plans share the repaired span
storage directly.
Promoted popup input translates points into the retained subtree while
authored events keep popup-local coordinates.
Layout changes animate by default: layout runs once at the final state, the
retained layout writer records each visible node's previous and new rect, and
the surface's layout animator writes interpolated painted rects onto those
nodes through snapshot paths on retained repaint frames, without another
Taffy pass. CSS box-geometry transitions only supply its timing. Moves under 8 px
land at once on a surface without input in the last second. Painted rects
feed paint alone: those nodes skip semantic projection and keep their retained
style and attribute fingerprints, and a box that only moved replays its
scene recording under a translation instead of recording again. Broad geometry
updates retain material batch summaries when preorder, paths, emitted slots,
material signatures and barriers all match. They refresh coordinate spaces and
scroll viewports for later sparse updates. Samples snap
to device pixels, so a frame that moves no pixel changes no node and presents
nothing, and element metrics, which report the final layout, are republished
only when it or a scroll offset changes. A promoted
popup keeps its final content size and grows its transparent padding to the
animation's envelope, so it is reconfigured once when the animation starts
and once when it ends. The padding reaches the compositor as window geometry
on the next commit; only a changed positioner sends `xdg_popup.reposition`.
Top-level layer surfaces and floating windows get the same kind of
transparent padding for the root's own shadow, outline and filter extents.
The synthetic surface root pads its layout by the leading reserve, so layout,
input and damage stay buffer-local; the input region (and a window's
geometry) is the content, and popup anchors on a window parent are made
geometry-relative.
Pointer hit tests skip a subtree whose painted extent, taken from the retained display list, excludes the point, but only while no change is pending and no layout animation runs; nodes without a recorded extent are always visited.
Text-only binding patches also retain focus scopes, disclosures and interaction
targets when all dirty paths preserve styles, state, geometry and non-text
attributes. Other input changes keep the ordinary reconciliation path.
Promoted tooltip animation ticks update only their popup paint generation;
child-only render work reconciles and paints child targets without painting the
parent. Inline tooltip animation still invalidates the parent surface.
Shared-tree popover animation advances style and layout only when an affected
popup has a presentation slot. A ready, unchanged parent does not bypass a
popup's frame callback or buffer backpressure. A change to the resource
registry wakes each affected surface when it can present. Input and script
changes can still prepare the shared tree immediately. When parent damage is empty,
painting opens no canvas session and retains the parent's complete GPU scene.
Only damaged targets record and draw pixels.
A popover whose popup is still to be created renders its parent without waiting
for the parent's frame callback. A new popup paints while its first configure is
in flight. The shell presents that canvas as soon as the configure arrives.
If the resource registry changed in the meantime, the popup repaints before
submission so the first frame uses the current resources.
A popup skipped with stale pixels because the compositor still holds its last
frame is repainted alone when that frame is released, even if the parent's
render has cleared the component's dirty state.
Child-surface requests
retain dependencies on trigger geometry, ancestor policy and descendant paint
extents, and refresh from the finalized dirty set. Identity/element validation
runs on structural changes; semantic reindexing reuses validated structure.
Cold semantic/XDG icon lookups use a private snapshot of shared binding maps
on the resource worker; filesystem search does not hold the committed registry
lock. A host-theme lookup probes only the theme directories that existed when
the theme index was parsed, each physical directory once through its
canonical path, and a name no size finds is cached for every size. A lookup
that finds nothing checks, at most once a second, whether those directories
are still the ones on disk, and parses the themes again when they are not.
Painting uses nonblocking prepared lookups, respecting unresolved
higher-priority candidates and showing no false missing marker while pending.
Asynchronous icon, glyph and image jobs track their requesting component instances,
including promoted child targets, and repaint only those consumers on completion.
Scene recordings wait for the resources requested by their own presentation
target.
A file icon or image whose pixels are not ready paints nothing until its job
publishes; it is rasterized on the frame only when no worker can run it. GPU
scenes draw box shadows and rounded gradients natively; the cached CPU images
behind them serve CPU raster only.
An icon lookup whose job also finds nothing is remembered and repaints
nothing; a later paint of that icon has it looked up again after 2 s, then at
doubling intervals up to 60 s, and only a lookup that finds it repaints the
consumers that painted the marker. A file whose raster or decode fails is remembered
until the file changes: an icon repaints once with the missing marker and no
later paint queues the job again. Decoded images have their own in-flight
budget, and one no paint takes is dropped after five seconds.
Editing an input's text re-projects that field's value, caret and selection on
the retained tree; only the bindings that read the handler's state changes are
patched, so typing does not rebuild the surface.
A frame that replaces the retained tree or the published frame frees the
previous ones on a bounded worker thread.
Showing a hidden surface restyles its retained tree rather than rebuilding it,
and a frame requested with nothing dirty reuses the retained tree, drawing
only when there is pixel damage.
A palette change can retain a visible surface's authored tree while dropping
its derived style and layout snapshots. The next paint refreshes the synthetic
root's font and context before resolving its children. Pending structural
changes or a different set of module token names require a full build.
A re-shown layer surface whose content is already measured sends its configure
at once and paints a single frame after the compositor answers; top-level
surfaces open straight into their resting styles, while promoted popups play
their entering frame. Once startup is idle, each never-shown hidden layer
surface is painted once into an unpresented canvas so its first show takes the
same path and its resources are already prepared. Window-capable layers are
not painted ahead; their scripts are compiled and their literal `<icon>` names
resolved at the authored size off the shell thread, so the first shown frame
finds those icons cached.
On glibc, the shell caps malloc at two arenas, so memory freed by one thread
serves the next allocation on another, and pins the mapping threshold at
256 KiB, so decoded images and rasters are mapped apart from the arenas and go
back to the OS when freed; startup, hidden-surface prewarm and
surface visibility changes schedule a worker to return free heap pages to the OS. Memory reclamation
waits until those changes have settled and the event loop has an idle turn.
It also runs ten seconds after the last click, key press, scroll, IPC command
or global shortcut, because a surface that stays visible can build and drop
whole panels in script.
It first expires the shared Luau realm's dropped registry slots and collects
its garbage, then drops cached decoded images and raster variants that no scene,
recording or upload still holds, and Skia's resource cache; a surface that
finishes hiding releases its canvas, so its recordings stop pinning images.
Scene canvases drop recordings of nodes the last frame did not paint. The
painting thread likewise drops the box-shadow, rounded-gradient, rounded-clip
and glass rasters nothing still draws, and keeps only the most recent theme revision in
its shared style caches, so a profile switch does not keep the previous
theme's resolved values. When a glyph fallback scan has left more than 32
file-backed font faces loaded, it also rebuilds its font system from the
published database, keeping face IDs, so only the faces still drawn load again.
A surface that presents through dmabuf drops its SHM buffers, and the shared
SHM pool returns to its minimal size once no surface holds one. Surfaces
repaint when the debug overlays start or stop needing CPU canvases, so none
keeps the other path's canvas.
A settings commit that changes the theme, mode, tokens, font family, icon pack
or wallpaper first keeps each visible surface's current frame: a copy of the
CPU pixels, or the last complete GPU scene, which already pins its resources.
At present time the shell mixes that frame into the newly painted one with a
weight falling over `--animation-duration-appearance`, counted from the first
new frame that has every resource it asked for (at most 250 ms), presents full damage
and asks for a repaint from the retained display list, since the mix replaced
retained pixels. The frame after the fade is presented unmixed, the old frame
is dropped and heap reclaim is scheduled. Reduced motion, a size change and
profile switches skip it.
A hiding surface stays mapped while its `mesh-surface-exiting` styles animate
and unmaps once it has painted them with no transition or keyframe animation
still running; its root's opacity transition, delay included, bounds the wait.
Showing it before then cancels the exit without restarting its animations.
Surfaces and popovers open out of their trigger: the shell remembers where on
the output the activated element was, and the component writes a scale and an
opacity about that point onto the laid-out panel nodes each frame, outside their
own transform. Only paint and damage see it: layout, semantics and input use the
resting panel, and popups reserve only its extent.
Unmapping destroys the layer or window role rather than committing a null
buffer, and showing recreates it: a configure already in flight when wlroots
unmaps a layer would otherwise be acked after the compositor discarded it.
The event loop includes input-repeat, temporary focus-grab and pending-frame
escape deadlines alongside component ticks and reload maintenance. Accepted
shutdown requests leave the current turn before rendering or waiting for another
event; teardown runs immediately.
Wayland dispatch and completed GPU scenes already queued in the backend wake the
next shell turn without another socket or worker notification.

Once the desktop's accessibility switch turns on, each shown top-level
surface is published on the AT-SPI bus as a window holding its semantic tree,
with promoted popovers inside their owner's window. Until then the shell opens
no window and converts no tree. A frame sends only the nodes its semantic diff
names; assistive-technology requests return as element actions on the shell
thread. The adapter's own thread does all D-Bus work. See
[09 §3](../spec/09-accessibility.md#3-accesskit-integration).

The core is also the session's polkit authentication agent when no other one
is registered. A task on the shell's async runtime serves the agent object on
the system bus and hands requests to the shell thread, which shows the profile's
`auth-prompt` root and relays the answer to polkit's own helper process from a
worker thread. On that surface and on the lock screen the shell consumes typed
text before the component and gives it only the length. See
[01 §5.4](../spec/01-module-system.md#authentication-agent).

Backend bridges replace adjacent queued state snapshots from the same provider
incarnation before they reach the shell. A shared bound applies to backend
messages through the final inbox. Ordered results and events apply backpressure
and keep their position between state publications. Frontend delivery shares
the admitted payload and its fingerprint across surfaces and Luau runtimes.
A backend that observes other interfaces receives their states and events
through a bounded queue of its own: the newest state per interface, and events
in order. Observing adds no demand. `mesh.sounds` uses it to turn events into
sounds in one place, whichever surfaces are shown; the shell resolves the sound
theme and passes the provider each cue's file. See [13](../spec/13-sounds.md).
Hidden surfaces, which do not paint, run the effects of a turn's updates once
before that turn's requests; updates published by a request settle at once, so
their reactions stay in its causal chain.

Output placement tracks the output of the surface the pointer or keyboard focus
last entered; hidden on-demand roots follow it and a shown one stays where it
opened. Scripts read their placed output as `surface.output`.

Hot reload uses a managed filesystem watcher that blocks on inotify and a
control eventfd; watch replacement and shutdown wake that wait directly. With
a healthy watcher, theme, settings and frontend metadata share a two-second
recovery deadline; the watch set itself is re-derived every ten seconds, since
the commits that change it reconcile it directly. Filesystem events request immediate
checks, while an unavailable watcher retains the shorter metadata-poll fallback.
Notifications retain their changed paths. Known settings writes bypass graph
loading when the configured profile matches the committed document; profile
notifications wait for pending durable writes before checking that identity.
Unknown paths, directory changes and watcher overflow keep broad reconciliation.
An input that does not exist yet is watched through its nearest existing
ancestor, where only the name leading to it counts: that ancestor can be `$HOME`.
The watcher binds again when such a name appears or a watched directory is
replaced. Host icon, font and data directories are not watched.
A reload recompiles the changed modules a host imports before checking the host
against their props. Source that does not compile is reported once and retried;
the last good component keeps running and is not quarantined for it.
A quarantined component runs no script, but it still takes theme, locale and
settings changes and its surface's visibility. The reload that recovers it
delivers the current service states again; service events are not replayed.
A component whose `module.json` changed with its source leaves the recompile
to the graph reconcile, which mounts a replacement with the new manifest.
A module whose manifest asks for a newer runtime revision than this process
(`mesh.minRuntime`) is never activated: every graph load keeps the version the
committed graph had, or leaves the module out, and records it as a typed
incompatibility. The catalog reuses a held module's compilation instead of
reading its source, and a held provider restarts from the script it last ran.
`mesh.packages` and `mesh.diagnostics` publish whether restarting into the
binary on disk or updating MESH fixes it; see
[01 §3.5](../spec/01-module-system.md#35-runtime-compatibility-meshminruntime).
A watcher-triggered graph reconcile reads and parses the on-disk graph on a
worker; requests that arrive during the read coalesce into one rerun, and a read
that raced a commit is discarded. A candidate that was rejected is not activated
again until its graph, module files, profile or settings change, or a delay that grows from
ten seconds to ten minutes has passed; a change held back during that delay is
tried when it ends. Graph changes observed during activation are coalesced and reconciled from the
latest filesystem state after the pending candidate commits or aborts. Profile
pointer and authored content changes also trigger reconciliation when the module
graph is unchanged; retired watcher events remain hints to reread current state.
Theme selection, mode and token changes compose candidates on a worker during
the live shell loop. Before persistence, the shell validates the graph,
activation, settings and profile revisions and the selected source fingerprint.
Durable writes remain serialized through the control-plane transaction.

The private shell control socket serves at most 64 clients concurrently and
reaps completed client tasks during service. Additional connections wait in
the socket backlog until a slot is available; idle clients have no timeout.
A starting shell replaces a stale socket but waits two seconds for a live one
and then exits, so a second shell cannot take over the first one's socket. A
shell removes only the socket it bound.

External programs automate the shell through a second socket,
`mesh/automation.sock`, that speaks JSON-RPC. Its connection tasks only frame
messages; the shell thread runs queued requests once per turn, after the session
lock is synchronised, and authorizes each when it runs. Grants live in the
shared settings document and name a client and the digest of its token. Trees
are built on request from the retained tree's semantic projection, so an unused
socket costs nothing per frame. `mesh-mcp` is a separate client process that
offers it to AI agents. See [11](../spec/11-automation-ipc.md).

During the profile migration, absence of `config/active-profile` preserves the
legacy root-graph decisions. When it exists, `config/profiles/<id>.json` owns
the desired composition: explicit roots/background services/providers/resources
seed an activation closure, and declared dependencies plus sole providers are
inferred before contributions are indexed. Installed source remains available
even when it is not part of that closure.

## Platform boundary

The [platform philosophy](../spec/00-philosophy.md) owns the boundary rules.
The core owns mechanisms that must remain consistent and enforceable:

- module loading, validation, graph resolution, and lifecycle;
- component and service execution;
- typed state, method, and event transport;
- capabilities, sandbox policy, and failure isolation;
- layout, rendering, input, accessibility, and Wayland presentation;
- scoped persistence, authoritative settings/package/profile transactions,
  runtime inspection, and structured diagnostics.

Modules own domain behavior and finished experiences. Settings UI, developer
tools, and package UI are ordinary `.mesh` components consuming built-in core
services. Panels, launchers, themes, and system integrations are replaceable
modules with no hidden privilege. Core owns the management mechanisms behind
those interfaces, including validation, precedence, and commit semantics.

Module execution runs in the shell process. Luau contexts on the same thread
share a sandboxed realm with separate environments. Each opted-in JavaScript or
TypeScript component instance owns a bounded QuickJS runtime. JSON snapshots
and synchronous actions connect it to the template. Public references and typed
interfaces provide explicit communication. Environment
privacy and capability checks do not imply a VM or a process per module.
Script errors require local diagnostics and bounded failure handling; native
process crashes are outside that isolation guarantee.

## Key abstractions

| Abstraction | Ownership | Purpose |
| --- | --- | --- |
| `ModuleManifest` | `mesh-core-module` | Canonical `module.json` representation |
| `SystemResourceCatalog` | `mesh-core-resources` | Cached host XDG icon themes and font families |
| `InstalledModuleGraph` | `mesh-core-module` | Resolved modules, interfaces, providers, and diagnostics |
| `InterfaceContract` | `mesh-core-service` | Typed service state, methods, events, and shared types |
| `ScriptContext` | `mesh-core-scripting` | Frontend script context and template bindings, including the optional QuickJS bridge |
| `BackendRuntime` | `mesh-core-scripting` | Luau service-provider execution and host APIs |
| `WidgetNode` | `mesh-core-elements` | Retained UI node with style, layout, and semantics |
| `FrontendCatalog` | `mesh-core-frontend-runtime` | Compiled frontend modules, contributions, and reload snapshots |
| `FrontendSurfaceComponent` | `mesh-core-frontend-runtime` | Component host implementing the shell adapter lifecycle |
| `Shell` | `mesh-core-shell` | Development-runtime integration point |

## Service architecture

Backend native event sources share a bounded, generation-owned stream lifecycle.
D-Bus, PipeWire, route netlink, inotify, Unix sockets and wlr foreign-toplevel
subscriptions wake backend coroutines; stream hooks can suspend without blocking
commands. Providers retain domain interpretation and fallback policy. Native
PipeWire loops own their protocol objects on an executor thread and wake on
cancellation; the other subscriptions use Tokio readiness. See
[backend host events](../modules/backend-events.md).

A component depends on an interface name and compatible version rather than a
provider module ID. Providers own their domain state and implement declared
methods and events. The core validates and transports those records; it should
not compute audio-, network-, or power-domain behavior or frontend display
state. Providers normalize host-specific data into stable domain contracts.
Built-in platform services are explicit core authorities, including settings
resolution and configuration transactions.

Provider selection is explicit when several compatible providers are enabled.
When exactly one compatible provider exists, the current graph may select it
automatically. Missing optional services degrade locally; missing required
services are graph diagnostics.

Module health has one authority in the shell. Each module record holds a
dependency layer (the graph plus a worker-thread probe of declared binaries), a
supervision layer and the provider's own `mesh.diagnostics` report; the worst
state is the module's health, and an interface takes its active provider's.
Changes are published as `mesh.diagnostics` state and events and as each
interface's `health` event. The probe re-runs on a timer only while a module
is missing a binary, and a returned required binary starts the blocked
provider under supervision. Graph findings about binaries are read through the
latest probe, so the inspector's graph view follows it without a graph commit.
A module held or left out for needing a newer runtime has a dependency-layer
record, and `mesh-shell doctor --health` prints the records of the running
shell. See [02 §5](../spec/02-installation.md#5-health).

An active backend that terminates, or one that fails while starting with the
shell, enters bounded recovery. The shell stages each
restart privately until it starts and, for a stateful service, yields a valid
snapshot, or fails it after 30 seconds. Failed candidates consume retry
attempts. Readiness starts the healthy uptime window, and automatic failover
preserves the session's quarantine exclusions.

## Shell profiles

Named shell profiles replace a single root layout decision. **Shipped:**
profile documents, scoped preferences, multiple root instances, the activation
closure, transactional live switching, and composition instantiation. A
profile is an instance of a **composition module** (`mesh.kind: "composition"`,
e.g. the shipped `@mesh/desk`) plus the user's deltas: root component
instances, surface placement, ambiguous service providers, resources, root
background services, and profile-scoped configuration. Required services
remain inferred from component contracts. A composition binds — it selects
providers and resources — but never owns them and holds no privilege of its
own; it can only select among what its member modules already declare.

Live switching is transactional: validate and prepare a candidate graph,
preserve identical service instances, initialize new surfaces, commit the
visible switch, and only then remove orphaned runtime objects. A worker reads
the candidate's graph, settings, locale and theme; a read that raced a graph or
settings commit is repeated. New providers
and the candidate's wallpaper decode start as soon as it is read, in
parallel with resource preparation and surface mounting. The commit waits for
them at most 250 ms after they start; a provider still starting is adopted and
serves contract defaults until its first snapshot, as described in
[01 §5.3](../spec/01-module-system.md#53-shell-profiles-and-live-switching).
The active-profile pointer is synced to disk on a worker right before the
commit, as a durable write that later settings writes wait for. A root whose
module fails to compile is left out with a diagnostic rather than rejecting
the switch. A provider is
identical when its module, authored settings and grants match; running ones
receive the new theme and locale as their ambient `__shell` context instead
of restarting. The previous profile's surfaces stay mapped until every visible
new surface has painted (at most 800 ms), then hide through the
`.mesh-profile-exiting` class (opacity 0 in the platform stylesheet; themes
such as `liquid-glass` add a 240 ms fade) and retire, so the desktop never
shows a gap between the two shells. Until they retire they receive no
settings, service or placement updates, so they do not rebuild ahead of the new
surfaces, and they paint with the theme and icon registry they were mounted with; an icon lookup they queue
binds that registry when queued, so a worker that runs it after they retire
does not resolve against the new profile's. Durable service-owned data remains shared while
configuration is profile-scoped.

Every node's computed style carries an interned context set id, inherited
like text properties, so `@context` rules, memo reuse and inherited
invalidation compare one integer. The theme carries what the design language,
the user and the composition write; each surface root adds its placed edge and
reduced motion at tree build. A change to the theme's part is a new theme
revision; a changed edge or motion policy rebuilds that surface's tree.

User layout preferences (`shell.layout`, such as `dock_side`) are applied while
a profile's effective settings are resolved: the composition's designed roots
are mirrored as the preference asks and the moved anchors land in the settings
store, so startup, a profile switch and a live settings change all place
surfaces through the one path, and the surface root publishes its placed edge
as inherited context.

Output placement runs on that placed anchor. The presentation backend reports
each output's connector name and logical geometry with a revision; once per
loop turn the shell compares that revision, `shell.outputs` and each root's
placement facts, and only on a change resolves every root through the pure
resolver in `mesh-core-surface-policy` (`split`, `primary` or `every`, with
background roots on every output). A root's own instance takes the first
output, or keeps the one it has while a root on several outputs still covers
it; the next configure carries it, and a changed output recreates only the
layer surface. Each further output gets a separate component instance,
`<root>@<connector>`, reading the root's settings and showing and hiding with
it. A surface placed on an output takes that output's size as its initial
container size before the compositor reports where it landed.

The root `config/module.json` remains the installed-module inventory and
legacy fallback for the absence of `config/active-profile`. Profiles are the
active composition boundary once `active-profile` exists. Core-provided
management operations are described in
[01 §5.4](../spec/01-module-system.md#54-core-provided-interfaces); further
service and tooling coverage follows the detailed specs rather than a blanket
target label for all management APIs.

## Directory structure

```text
crates/
  core/
    foundation/     cross-cutting contracts, data, and host resource discovery
    extension/      modules and service interfaces
    ui/             components, elements, interaction, animation
    frontend/       compilation, hosting, rendering
    runtime/        sandboxed Luau and backend execution
    platform/       Wayland integration
    shell/          running-shell composition
  tools/            CLI, LSP, MCP server and the module library builder
modules/             shipped editable module sources
config/              current development graph and settings
docs/spec/           public shipped/target contract
docs/                current author and maintainer guidance
docs/BACKLOG.md      the single list of open work
.planning/STATUS.md  what is in flight now
.planning/log/       dated, append-only history and measurements
```

Detailed crate dependency rules are documented in
[crate boundaries](../crate-boundaries.md).

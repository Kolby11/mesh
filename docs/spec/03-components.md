# 03 — Components & Props

> Part of the [MESH Specification](README.md). Syntax reference:
> [`../frontend/mesh-syntax.md`](../frontend/mesh-syntax.md), element taxonomy:
> [`../frontend/elements.md`](../frontend/elements.md).

A **component** is a user-authored reusable `.mesh` unit composed from core
elements and other components. A component module exports one primary public
component and may contain private internal components and explicitly declared
public contributions. Component modules have module kind `ui`; optional
`mesh.surface` gives one default placement, and a shell profile may mount any
`ui` module as a root. See [01 §3.2](01-module-system.md#32-module-kinds).
Configuration belongs to the component's source as a typed `<props>` public
API; packaging stays in the manifest.

The [platform philosophy](00-philosophy.md#4-elements-enforce-shared-standards)
defines which behavior belongs in elements and which belongs in components.
Settings and devtools UIs use this same component model and built-in core APIs.

## 0.1. Incremental source indexing

**Status: shipped.** Installed-graph construction validates module manifests and
activation separately from frontend source indexing. The shell compiles each
primary entrypoint and extension-point contribution independently, reuses
unchanged compiled entries by manifest/source fingerprint, and records a
module- or contribution-scoped diagnostic when a `.mesh` or Luau source fails.
One invalid source therefore does not make unrelated graph-authorized modules
disappear. The failed source remains in the watch set so an edit can retry its
index entry without mutating the resolved graph.

## 1. The `.mesh` file

```
<props>                 typed, defaulted, localized configuration (§3)
<template>              XHTML-like markup: elements, {expressions}, components
<script lang="luau">    state, lifecycle, handlers (real Luau VM)
<style>                 CSS-like styling: var(--…) tokens, prop(…) references
```

**Status: shipped**, including component `<props>` (§3).

Component rules (shipped):

- Keep files small; extract list items and distinct UI blocks into components
  under `components/`, imported with
  `local ItemRow = require("./components/item-row.mesh")`. Imports are derived
  from the Luau AST; script source is preserved unchanged. Legacy
  `import ItemRow from "…"` statements are unsupported and must migrate to
  `local ItemRow = require("…")`.
- A module imports another module's default component with
  `local Volume = require("@mesh/volume-widget")` and one of its named
  exports with `local Mixer = require("@mesh/audio/mixer")`, where `mixer`
  is a key of the exporter's `mesh.provides.components`
  ([01 §3](01-module-system.md#3-the-manifest--modulejson)). Both need the
  exporter in `mesh.uses.modules`. A named export takes props, callbacks,
  `bind:this` and projected content like any component, and its public
  `<props>` and slots are checked at the import. Importing a name the module
  does not export is a composition error that lists the module's exports.
- Bare non-local script assignments are public reactive members; templates
  bind `{name}`. `local` is private. Scripts and hooks can access `self`
  (`self.meta`, `self.storage`, and component event channels).
- Content between an imported component's tags is projected into the
  child's `<slot>` outlets; the child reads which slots were filled from the
  read-only `slots` table (§2.3).
- `bind:this={ref}` is a **live reference** into the child's environment (all
  current same-thread contexts share a single Lua realm, each in its own
  `_ENV`): reads see current values, calls are synchronous, and named event
  channels cross the boundary (`ref.Changed:on(fn)`). Host internals and
  lifecycle hooks stay private.
- `refs.<name>` is the element-node analog: last-painted geometry/state reads
  plus imperative actions (`focus`, `blur`, `click`, `scroll_into_view`,
  `scroll_to`, `set_value`) routed through the real interaction paths. Ref
  names resolve surface-wide for the surface's own module. In a component
  imported from another module they cover only that module's nodes, for reads
  and actions alike. The surface's module sees an imported module's nodes, but
  not the text of its masked inputs. Geometry reads are published to the root
  and to every child instance whose own script or template reads `refs`.
  `scroll_into_view` reveals the target inside its own surface. In an open
  child popup this moves the popup's scroll containers and leaves the parent
  scroll position alone. Closed popups and hidden, disabled or inert owners
  cannot be used to reveal descendants. When a handler inserts or unhides
  its target, the last pending reveal resolves once after the next layout.
  It expires if the target is still missing or cannot receive the action.
- Service data comes from interface proxies (`require("mesh.audio@>=1.0")`);
  display state (icon names, labels) is computed in the component's own
  script — never injected by the core.

**Shipped incremental updates:** script writes and service-field changes whose
template readers are all recorded element bindings patch those attributes and
text in place by default.
Patched nodes still receive style, layout, accessibility, and damage updates.
The compiler resolves binding targets to typed core properties (or explicit
free-form attributes); setters report their change classes. A binding index
retains target paths between template rebuilds, so patches do not rediscover
targets by walking the tree.
Keyed native loops with fixed-shape bodies retain their ordered unique string
or numeric keys. Bindings for the same iteration share an immutable snapshot
of its locals. Replacing a collection or mutating an item in place patches
only changed items when those keys stay unchanged. Key, order or length
changes reconcile the template. Event handlers in the body are
re-bound to the patched item's locals. Nested keyed loops can patch a changed
outer item when the inner iterables and keys depend only on loop locals and
the inner key sequence holds. When a source is also used in a normal binding,
every loop and child prop reading that source must have a retained target.
An empty, windowed or nested loop without its own target therefore still
triggers reconciliation. Other nested control flow, component instances
and two-way bindings keep the rebuild path. Writes made by handlers during input
dispatch patch once the dispatch returns.
Collection snapshots still require item comparisons. Plain item-field key
references reuse validated keys when their dependencies are unchanged; complex
keys retain runtime validation. Write-time indexed collection tracking remains
a target. Template function calls can patch
element properties, with conservative invalidation for captured public state.
For recorded, non-loop child component boundaries, changed one-way prop
bindings (including function calls) update covered inputs in parent-to-child
order. A mounted local component, named export or imported UI component can
forward a value into another component, an element binding or both. The
runtime patches the affected bindings in place. A script or effect that
writes a declared prop updates its CSS `prop()` values on the next paint,
even when only styles read it. Callback and live-reference writes in
neighboring instances join the same batch. The child runtime, prop validation
and script-override precedence are preserved.

An input that controls a branch, a list or other content outside binding
coverage queues a refresh of the affected child subtree at paint. Repeated
writes coalesce while references keep the last painted geometry. A refresh
updates layout, interaction and retained indexes conservatively.
Readers in structural conditions, unsupported loop sources or keys, unkeyed loop bodies,
unrecorded component boundaries, two-way component props or handler bindings
use template evaluation and retained diffing instead. Service updates and reactive-effect writes patch together;
failed expressions retain the last good tree and use normal failure reporting.
A service update whose changed fields no evaluated expression reads settles
effects at delivery. When they write nothing a template or style reads, no frame is
scheduled.
The script body runs once as setup. Templates, lexical helpers and
`computed(fn)` derive presentation. A computed is lazy and cached: it runs when
read and stale, tracks the globals it reads by name, service fields, props,
settings, locale, storage and other computeds, and notifies readers only when
its result changes as data. A `local` computed is a callable handle; a computed
assigned to a global reads as its value to scripts, templates and `bind:this`
parents, is published as ordinary state (so its template bindings patch like
any global's) and rejects assignment. Failures report the computed's name, file
and line and keep the last value; cycles fail naming their path.
`effect(fn)` runs reactive side effects with tracked reads of
public globals (scalar and table) and service fields, conservative prop and
settings invalidation, per-callback budgets, and bounded settling. A table
global an effect reads by name re-runs it on replacement or in-place change;
one it holds only through an earlier alias re-runs it on in-place change. A
service update re-runs only the effects that read a changed field, whatever
order they are registered in. A component's first effect run sees the values its
parent's markup set. Host requests and published events produced by
paint-time effects are queued at that paint boundary with the component's
origin; the shell schedules immediate work instead of waiting for another input
handler. A returned cleanup runs before replacement and on reload or unmount; the returned handle supports idempotent `cancel()`.
`render(self)` is no longer scheduled and compiled components receive a
migration diagnostic. Finer structural reconciliation remains a **target**.

**Shipped Luau collections and local events.** `mesh.collection(initial?)`
exposes immutable array snapshots to computed values and effects. Each
successful edit publishes one replacement and consumes one computed slot
per collection. `module.event(name, schema)` declares an instance-local
channel before first use. Both emit aliases validate the named fields and
deliver an immutable data snapshot. Cross-module events remain declared
by interface contracts. Reload and failed setup drop tasks and subscriptions.

**Shipped Luau jobs.** Frontend and backend `task.job(fn, ...)` defer
execution to the next dispatch, pass a bounded progress reporter to the
callback and expose `:poll()` and `:cancel()`. Cancellation drops future
resumptions. In-flight host operations can still finish. Each dispatch runs
only tasks already due at entry, once per task. Task handles are scoped to
their issuing queue. See the [scripting guide](../frontend/mesh-syntax.md).

**Shipped event functions:** event attributes are full Luau expressions resolving
function values, including private locals, table members and inline closures.
An outer call is deferred event-call sugar: authored arguments evaluate at
invocation, followed by event arguments; method calls retain normal `self`.
A component's own event channel can also be bound directly, for example
`onclick={self.Activated}`; dispatch forwards the event payload to its
subscribers. A `nil` value disables an optional handler; other non-function
values are diagnosed. Loop locals are captured per rendered iteration. Component callback attributes
are actual Luau functions, callable and forwardable by the child without JSON
serialization. They preserve the defining environment and grants; removal
restores the child's authored binding. Opaque runtime leases expire on owner
reload or unmount, use normal execution budgets and local diagnostics, and
admit at most 4096 live bindings per component. Stable function references and
equivalent deferred calls reuse their leases. Reassigning a referenced function
invalidates its template binding even when JSON state did not change.
A callback attribute is one named `on` followed by ASCII letters only; every
other attribute is a value binding, and a value binding that evaluates to a
function is rejected with a diagnostic naming that rule. `<props>` has no
function type: its declarations are static, persistable data.
Backend and interface props remain targets (§2); this function transport is
for component callbacks.

An interactive target can opt into non-primary presses with `onauxdown`.
The event includes the Linux button code. It does not activate the target,
start a drag or move focus.

Primary pointer drag handlers (`onpointerdown`, `onpointermove`, `onpointerup`)
use logical surface coordinates and retain the pressed target through release,
including outside its bounds. Target removal ends capture. The
[syntax guide](../frontend/mesh-syntax.md#keyboard-focus-and-traversal) describes
focused keyboard input for the same controls.
A text input or component following an `{#if}` or `{#for}` in the same container
keeps its focus and edit state when that block changes the number of siblings. A
component that replaces a different one in another `{#if}` branch does not inherit
its predecessor's focus, edit state, scroll offset or transitions.
Slider `onchange` receives value changes during pointer interaction and keyboard
steps. `onrelease` receives the final pointer value and each keyboard step's
value, allowing a handler to commit without persisting every drag movement.

**Shipped two-way value bindings:** `bind:value="variable"` on inputs and
sliders and `bind:checked="variable"` on checkboxes/switches assign user edits
through ordinary Luau callbacks in the owning component scope. Text, numeric,
and boolean values retain their types. The assignment precedes an authored
`onchange` callback, resolved at change time. Targets are initialized variable
names; reactive public members notify template readers and effects. Loop-local
snapshots, table paths, and unsupported element/attribute pairs are rejected.
`input type="range"` and `input type="checkbox"` bindings lower to the native
slider and checkbox controls. See the [syntax guide](../frontend/mesh-syntax.md#two-way-binding).

Keyframe names resolve in the node's authoring component first, then the module
entrypoint and active theme. Local/imported component source ownership is preserved
through composition, and animation source caches include that ownership so matching
names in separate components do not share rules. Animation durations use explicit
CSS time units (`240ms`, `0.24s`) or a theme duration token
(`var(--animation-duration-short)`), which counts as milliseconds; small bare
integers are iteration counts ([04 §10](04-styling.md)).

A keyed loop preserves the runtime of a child whose key remains rendered,
including when the items reorder. Removing a keyed child from the rendered
tree unmounts its runtime and its embedded descendants. Pending tasks and
reactive effects are cleaned up. Rendering the key again mounts a new instance
and reads any persisted settings or storage through the usual APIs.

Adjacent inline expressions preserve a word separator when the author places whitespace between them. For example, `<text>{n} GiB</text>` renders the value and unit separated by a space.

### JavaScript and TypeScript component scripts

**Shipped:** Frontend scripts may select `js`, `javascript`, `ts` or
`typescript` using the script block's language attribute. QuickJS executes
each instance in process with its own globals, heap limit and callback budget.
SWC strips erasable TypeScript syntax. A JSON-compatible `model` supplies
template state. Calling `dispatch(...args)` from a template runs the component's
synchronous handler and publishes its resulting model. Components can declare
both `saveState()` and `restoreState(saved)` to persist a JSON value across
clean unmounts. The shell scopes the value to the component instance and
applies the usual callback and storage limits. See the
[authoring example](../frontend/mesh-syntax.md#javascript-and-typescript).

**Shipped:** `mesh.props` is a deeply frozen snapshot of the component's
effective value props, available during script evaluation. When the host
publishes changed inputs, the bridge replaces the snapshot before calling the
optional synchronous `onUpdate()` hook. Unset props are absent. This API
does not expose callback functions or write through to user preferences.

**Shipped:** a frozen `mesh` global reaches services and timers.
`mesh.use(spec)` returns a live, read-only view of an interface: its state
fields as properties, each contract method as a function, and
`on(event, handler)`. Static imports come from direct calls on the global
`mesh.use` with a quoted string or a template literal without substitutions.
Comments, string contents and calls on locally defined objects do not declare
imports. Each import goes through the usual `require`, capability, version and
feature checks. Unimported specs throw. State fields are
replaced in place when the service publishes, then an optional top-level
`onUpdate()` runs; reading a view tracks every contract state field. A method
call, `mesh.after(ms, fn)`, `mesh.every(ms, fn)` (at least 16 ms), `on` and
`mesh.cancel(id)` only queue work and return an id. After each synchronous entry
(initial evaluation, `dispatch`, `onUpdate`, a timer, an event handler,
`onResult`, `restoreState`) the component publishes its model, then a Luau
bridge performs the queued work through the ordinary proxy (typed arguments,
`{ok = false}` on a denied method), `task.delay` and the event channel, within
the instance's task and callback budgets. When the script declares
`onResult(id, result)`, a queued call's completion snapshot, or its immediate
refusal, is delivered to it. Any entry that returns a Promise fails.
`mesh-shell types --target typescript` writes `mesh.d.ts` and one
`<interface>.d.ts` per contract, so `mesh.use` returns a typed view. The
`@widgets/media-pill` module is the reference component.

### 1.1 Popovers and escape-bounds UI

**Status: shipped.** Surfaces are containers, not authoring units. An in-tree
`<popover open>` is authored inline and *deterministically* promoted to a
compositor `xdg_popup` child surface when shown (content-driven size,
compositor anchoring, grab/hover-bridge dismiss owned by the core).
Deferring or cancelling the close of a child popup preserves the parent’s
animation timeline. Embedded popup wrappers stay out of layout flow whether open or closed; their geometry
and parent flex gaps cannot displace visible trigger content. Popup anchor,
gravity, offsets and edge constraints apply to the laid-out content rectangle.
Transparent shadow/filter buffer reserves remain outside its `xdg_surface`
window geometry and do not push visible content away from screen edges;
compositor size replies resize content while preserving those paint reserves.
The first popup frame uses its parent's display scale. A preferred scale
from the compositor then applies independently, including across repositioning.
Sway 1.11 skips constraint adjustment when a layer popup is repositioned.
On Sway, MESH applies the enabled flips and slides along axes the parent
layer spans. The popup keeps its existing surface and grab. Fixed axes and
popups wider or taller than the available span remain compositor-managed.
When the popup's content resizes, its layout animation
([04 §10](04-styling.md)) starts where the old content was on screen; the
popup keeps its final content size and anchoring, and the room the animated
box needs joins those transparent reserves until it settles. The edge
selected by gravity stays pinned even when another resize interrupts the
animation. An upward-opening popup keeps its bottom edge at the trigger.
Closed embedded popovers contribute no scroll extent or addressable input
targets to their ancestors. A standalone popover root takes visibility
from its surface. An open child popup escapes its owner's clipping rectangle
while retaining the owner's hidden, disabled and inert states.

On an `xdg_popup` grab, the core uses the matching seat and serial from the
pointer button or physical key that opened the popup. Each credential works
once, only for the owning component. It expires 500 ms after button release
or key press. Repeats and simulated events cannot issue credentials. Small
menus are embeddable `ui` modules with no surface geometry; only
true top-level surfaces own `mesh.surface` placement.

An absolutely positioned box that escapes its surface (and no clipping
ancestor or popover holds it) gets an overflow copy: a child popup at the
box's exact position, never flipped or slid by the compositor, painting the
box's whole subtree. Escaping descendants of a copied box get no copy of their
own. While another component shows a popover on the same output, the copies are
taken down, and the box is clipped at its surface until that popover has closed:
popups of different surfaces have no order MESH could set, so a copy might
otherwise cover the open menu. A popover opened from the box's own surface
leaves its copy in place.

A popup whose content changes while the compositor still holds its last frame
is painted when that frame is released, even if its component has nothing else
to render. A resource change can refresh the parent immediately. Once the parent
is current, a blocked popup waits for its own frame callback or buffer release.
If resources change before a popup's first configure, it replaces its cached
frame before presenting.

Tooltips that do not fit inside their owning surface are promoted to a child
popup. Their enter animation repaints that popup independently; it does not
invalidate the parent surface. Inline tooltips repaint their owning surface.
The final animation sample is applied even when a tick arrives after its deadline.
Promoted popover animation advances the shared component tree, but frames with
no parent damage preserve the parent's pixels and complete GPU scene. Changes
to the trigger or other parent content still repaint the parent normally.
Covered binding writes, including timer updates, continue to patch retained nodes
during child enter/exit transitions; lifecycle classes are restored and reapplied
without forcing a template rebuild. Shape-stable service updates that miss
binding coverage may reuse unaffected authored branches during child lifecycle;
these fallback frames keep conservative retained reconciliation. Structural
writes retain the rebuild path.

## 2. Sizing — CSS is the engine

**Status: shipped.** Every surface and component is sized by CSS measurement
of its root box: `width: 100%` spans, fixed lengths pin, `fit-content`
shrinks, `min-*`/`max-*` clamp. Manifest sizing fields do not exist. The
show/hide transition is CSS on the root, on top of the default motion
[out of the trigger](04-styling.md#opening-from-the-trigger). Script-side calculation reads
measured geometry from `refs.*`, computes a **value**, assigns it to a prop;
CSS re-consumes it next frame — one shared named value, no geometry fight.
Imperative `refs` geometry writes are the documented last-writer-wins escape
hatch, not the default path.

Material and themes inheriting its text rule use `height: auto` for text.
Each label is sized by its font, line height and wrapping unless a component
or a theme overrides that height.

For a top-level layer surface, the component root's measured border box is also
the compositor geometry. Its resolved CSS `margin` edges become layer-shell
margins, and the anchored outer edge (border-box extent plus that edge's
margin) becomes the exclusive zone. The root may set
`exclusive-zone: none` for an overlay or HUD; the default is `auto`. These
values are derived after layout, so a CSS or prop-driven size change updates
the compositor request together with the pixels. `mesh.surface` contains no
exclusive-zone or margin numbers.

### 2.1 Author-declared customizable slots

**Status: shipped.** A component may expose selected regions to profile-level
visual composition with a named slot whose mode is customizable and whose
extension-point names a versioned UI contract. Slot identity and mode are
static, and the matching host manifest record declares compatible defaults.

The persisted node is a component placement, not a serialized WidgetNode and
not another UI language. Version 1 stores a stable placement id, a public
extension-point contribution reference, literal exposed prop values, and list
order. Elements, arbitrary nesting, Luau expressions and handlers, bindings,
styles, and surface policy remain source-level authoring.

Coders change fixed structure and precise behavior in component source. Visual
editors arrange only compatible public components inside the regions the author
chose to expose. An editor is a replaceable `ui` module consuming the
generic `mesh.composition` interface. Its revision 4 `edit` method stages
root and slot placements with exposed instance preferences and scoped CSS.
The [service contract](01-module-system.md) defines validation, preview and
history. The bundled Layout Editor implements the controls in Luau.

When a user selects an element, `mesh.debug.inspected_element` includes the
last 32 tags along its path, including the selected tag, and a child count.
If the owning script context is available, `script` gives its component ID,
state generation, up to 32 template and 32 background service names, queue
counts, Luau heap estimate and limit, and interpreter checkpoints. During
profiling, `cpu_us` records cumulative thread CPU time in its callbacks,
excluding nested callbacks. A new profiling session resets CPU time. Heap
attribution in a shared realm is approximate. No private state values are
copied into this record.

Runtime revision 3 lets the same editor mount or deactivate installed roots
with [`apply_roots`](01-module-system.md#54-core-provided-interfaces).
Use `apply_node_slots` for moving an ordered placement across exposed slots.
Each operation checks the generation read with the composition. After a
conflict, read the current snapshot before proposing another edit.

### 2.2 An embedded component's root is the parent's flex item

**Status: shipped.** A component embedded in another component's template lays
out as if its root element were a direct child of the element that contains it.
The root's `flex-grow`, `flex-shrink`, `flex-basis`, `align-self`, `width`,
`height`, `min-*`, `max-*`, `aspect-ratio` and `margin` act in that parent's
flex container, and their percentages resolve against that parent's box. A
root that sets no flex-item property keeps its content size, and a root that
clips its overflow has a zero automatic minimum size, as in CSS. An
`align-self: auto` root follows the parent's `align-items`.

A resize can reuse an unchanged embedded template. Layout still resolves
percentages against the new box. The runtime keeps size-dependent templates
current across local components, imported components and slot contributions,
including `@container` rules on projected content.

Runtime revision 3 accepts `space-evenly` for `justify-content` and
`align-content`. The first shares free space equally before, between and
after items. The second applies that distribution to flex lines on the
cross axis.

The instance's synthetic wrapper node (which carries instance identity, slot
provenance and the instance's props) takes those properties during layout and
its root fills it exactly, so the wrapper and the root report the same box.
This holds for local and imported components and through a component whose
root is itself a component. An `absolute` or `fixed` root is out of the
parent's flow too: it takes no space or `gap` there, and its insets and
percentages resolve as they would for a direct child of that parent. `z-index`
is the exception: on a component root it orders nothing outside the
component, so stack a positioned component by its place in the parent's
markup, or set `z-index` on a box around it. All this applies when the
template has exactly one root; a template with several roots and a promoted
popover keep the wrapper as an ordinary box sized by its contents.

### 2.3 Content projection

**Status: shipped.** A parent passes child content into an imported component
by writing it between the component's tags. The child places it with `<slot>`.

```html
<!-- parent -->
<Card title={name}>
  <text>{body}</text>                      <!-- default slot -->
  <Devices slot="detail" />                <!-- named slot -->
  <row slot="actions"> <button onclick={save}>…</button> </row>
</Card>

<!-- child (card.mesh) -->
<box class="card">
  <text>{title}</text>
  <slot />                                  <!-- default content lands here -->
  {#if slots.actions} <row class="bar"><slot name="actions" /></row> {/if}
  <slot name="detail"> <text>{t("card.empty")}</text> </slot>   <!-- fallback -->
</box>
```

- A `<slot>` **without** `extension-point` is a projection outlet. It renders
  the content the parent passed for its `name` (`default` when omitted) and
  adds no element of its own: the content becomes children of the element
  that contains the outlet. A `<slot>` **with** `extension-point` hosts
  contributions (§2.1) and takes no children.
- `slot="name"` is a static attribute on a **direct child** of a component
  instance, element or component. Children without it, including `{#if}` and
  `{#for}` blocks and text, go to the default slot. Several children may
  target one slot and keep source order. `slot` anywhere else is a parse
  error. `<slot slot="x" name="y" />` forwards this component's own slot `y`
  into the child's slot `x`.
- Projected content is evaluated in the **parent's** scope: its state,
  handlers, loop locals, imports, module id and module-scoped styles. It runs
  with the parent's grants and environment, never the child's. A component
  instance inside projected content is an instance of the parent.
- It is placed in the **child's** tree, so layout and inherited values (text
  style, custom properties) come from where it lands. A `prop()` reference in
  the parent's styles therefore resolves against the nearest instance above
  the node; a child that declares a prop of the same name shadows the
  parent's for projected nodes.
- The child reads `slots.<name>` in template and script: `true` when the
  parent filled that slot, `nil` otherwise; `slots.default` is the default
  slot. The table is read-only and is fixed by the parent's source, so it
  never changes while an instance lives. A slot is filled when the parent
  wrote any child for it, even one that currently renders nothing.
- An outlet's own children are fallback content, rendered in the child's
  scope when the parent filled nothing.
- Filling a slot the child does not declare is a compile error
  (`unknown_slot`, naming the child's slots).

Child-to-content data passing (scoped slots) is not part of the model.

**Update paths.** Bindings inside projected content are recorded against the
parent, so a parent write that only changes them is patched in place inside
the child without rebuilding either template. An instance that holds
projected content is reused from the component memo only while nothing in the
parent's runtime subtree changed. Its props can still patch in place.
If a prop controls its structure, rebuilding the instance also rebuilds
its parent because the parent supplies the slot content.

## 3. The `<props>` block

**Status: shipped** for `.mesh` components. Backend and interface declarations
remain target work (§5).

One declaration per configurable value; everything else derives from it.
The block contains one ordinary Luau table literal, parsed statically with
`full_moon`. It never executes code. Use `=` fields, `{ ... }` sequential arrays,
commas or semicolons, quoted strings and normal Luau comments/escapes. Literal
string keys (`["name"] = ...`) share the identifier-key namespace. Values may be
string/finite-number/boolean literals, literal arrays, or `t("key", "fallback")`
label metadata (one string key and an optional string fallback). Unary numeric
minus and scalar parentheses are supported; globals, arbitrary calls, computed
keys, functions, interpolation and other expressions are rejected with source
spans. Defaults keep their existing type, range and CSS-domain validation.

The former `name: { type: ... }` notation and square-bracket arrays are rejected;
migrate them to `{ name = { type = ... } }` and `{ ... }` arrays. The same static
parser is exposed as `parse_prop_declarations` for future declaration consumers;
backend/interface props remain targets, without an alternate grammar.

```html
<props>
{
    width = { type = "size",  default = "fit-content", label = t("var.width") },
    density = { type = "enum",  options = {"compact", "cozy"}, default = "cozy",
                label = t("var.density") },
    show_pct = { type = "bool",  default = true, label = t("var.show_percent") },
    gap = { type = "size",  default = "var(--spacing-xs)" },
    accent = { type = "token", default = "color-primary" },
    icon = { type = "icon",  default = "audio-volume-high" },
    anim_ms = { type = "duration", default = 120, min = 0, max = 1000 },
}
</props>
```

Fields: `type` (required), `default`, `label`/`description` (`LocalizedText`,
resolved through the module's i18n catalogs — [07](07-i18n.md)), `options`
(enum), `min`/`max`/`step`/`unit`, `expose` (default `true`; `false` =
CSS/script-only internal knob, no settings row), `secret` (`true` only on an
exposed `string` without a default: the value is masked and kept from other
modules, [08 §1](08-settings.md#secret-settings)).

### 3.1 Three projections

```
<props> entry ──► prop(name) in <style>     (typed, component-scoped CSS reference)
             ──► props.name in <script>     (reactive read/write)
             ──► generated settings row     (typed control + i18n label → settings store)
```

`prop()` is deliberately **not** `var(--…)`: prop names are component-scoped
(two components can both declare `width` with zero interaction), and `prop()`
is a typed reference checked at the use site — `width: prop(density)` is a
compile error. `prop(name)` is usable anywhere `var()` is, including inside
`calc()` and shorthand positions; substitution happens with `var()` in the
same pass, before `calc()` evaluation, and each position type-checks against
its sub-property's domain.

An embedded instance's `prop()` always resolves to that instance's value, on
the first build and on later restyles alike, for local components and for
components imported from other modules, including inside a `<popover>`
promoted to a child surface. When a component's only root is another
component that hosts a popover, the inner instance keeps its own defaults,
bound props and style scope. Style rules are scoped to their module
([04 §6.1](04-styling.md#61-selector-support--cascade-order)), so a rule that
reads `prop(ink)` never lands on another module's node, where `ink` would
resolve against the wrong instance or not at all. A value may itself be a `var()` reference
(`default = "var(--color-on-surface)"`) and resolves against the theme where
it is used. **Shipped.**

A prop value is resolved in the scope of the module that wrote it. When a
template passes a value naming one of its own module's tokens to a component
from another module (`<ProfileSwitcher menu_surface="var(--deck-metal)" />`),
the runtime rewrites that reference to the explicitly qualified token
(`var(--\@mesh\/tapedeck-deck\.deck\.metal)`, see
[04 §4](04-styling.md#4-module-theme-contributions-meshtheme)) before the
child receives it, so the child — and any component it passes the value on
to — resolves the author's token even when it declares a token of the same
name. Root tokens and names the author's module does not declare pass
unchanged. **Shipped.**

### 3.2 Types

| Type | CSS yields | Lua | Generated control |
| ---- | ---------- | --- | ----------------- |
| `size` | length / `%` / sizing keyword | string/number | length input |
| `number` / `int` | unit-suffixed number | number | numeric / slider |
| `bool` | `0` / `1` | boolean | toggle |
| `enum` | chosen string | string | dropdown / segmented |
| `string` | string | string | text field |
| `color` | color literal | string | color picker |
| `token` | resolved theme token | string | theme-aware token picker |
| `duration` | `<n>ms` | number (ms) | numeric |
| `icon` | logical icon name | string | pack-aware icon picker |

A `token` value names a theme token in CSS (`color-primary`, `--color-primary`)
or canonical dotted (`color.primary`) form, or is a `var(--…)` reference.
Names project as `var(--color-primary)`, so `prop(accent)` resolves through the
active theme like a direct `var()` read; `var()` values, including fallbacks,
project unchanged. Hex colors and other literals are rejected; use `color` for
those. Token defaults count as static reads for the semantic-contract warnings
in [04 §2.1](04-styling.md#21-semantic-token-contract), as do `var()` defaults of
`color` and `size` props.

`token` binds config into theming ([04](04-styling.md)); `icon` binds into
icon packs ([05](05-icons.md)): defaults and overrides must resolve against
installed packs (compile diagnostic otherwise), and declared icon props feed
the module's `iconRequirements`.

Validation is enforced three times with one value grammar (the CSS value
parser, not a second parser): compile time (defaults, settings overrides,
instance attributes), authoring time (LSP completes type-scoped values,
`props.<name>`, `prop(<name>)`; hover shows type/default/label), and runtime
(typed settings controls; script writes coerced/validated before reaching
CSS).

For an imported component tag, attribute completion offers public prop
declarations and callable callback attributes. Member completion through
`bind:this` uses the child's public script API.

## 4. Precedence — one specificity ladder

Every prop resolves to **one value** before `prop()`/`props.name` reads it.
Lowest → highest:

1. **Author default** — `<props>` `default`.
2. **User global setting** — "all mixers compact"; the primary user knob.
3. **Author instance prop** — `<VolumeMixer width="320px"/>`; protects the
   layout the author built here.
4. **User per-instance setting** — overrides the author's value at this exact
   placement, while remaining available beneath temporary runtime overrides.
5. **Script assignment** — `props.width = computed` (reactive).
6. **Imperative `refs` geometry write** — advanced, last-writer-wins.

Scripts have final control of effective props, subject to type validation and
core invariants. A runtime assignment does not overwrite a persisted user
preference; persistence requires the settings service. Scripts must be able to
inspect the underlying user value even while their assignment wins, so they
can honor it, constrain it, or temporarily override it intentionally. Neither
script writes nor imperative geometry bypass permission or surface constraints.

**Shipped — layer introspection:** `props.source(name)` → winning layer
(`"script"` while a script assignment differs from the host-resolved value);
`props.at(name, scope)` → raw value at
`"default" | "global" | "instance" | "per_instance" | "script"` or `nil`. An
unknown scope is a runtime error, and an undeclared prop answers `nil`. The
helpers are served from the `props` table's metatable, so `source` and `at`
are reserved and rejected as declared prop names.

For example, a component can read a requested width from the user layer, clamp
it to the available area, and assign the result to `props.width` while leaving
the saved request intact. Settings and inspection UI should distinguish the
saved preference from the runtime result and its winning layer.

Storage shape and namespace rules live in [08 — Settings](08-settings.md);
per-instance keys reuse the existing composition instance key
(`{host_instance_key}/import:{alias}`), and root-graph instances
([01 §5.1](01-module-system.md)) prefix it with `module-id#instance-id`.

## 5. Props everywhere (non-`.mesh` modules)

**Status: target.** The same grammar covers the whole system, so settings UI
generation has one input model:

- **Backends** open `main.luau` with a statically parseable block, Luau
  syntax, same semantics:

  ```luau
  props {
    poll_interval = { type = "duration", default = 500, min = 100 },
    device_filter = { type = "string", default = "" },
  }
  ```

- **Interfaces** declare provider-swap-surviving shared props in the
  contract JSON inside `module.json` (`contract.props`); every implementation
  reads them under the contract's settings namespace ([08 §4](08-settings.md)).
- **Shell core** declares its own knobs (tooltip timing, activation keys, …)
  with the same declaration model, generating the shell settings pages.

This replaces the `mesh.provides.settings` schema boilerplate everywhere.

## 6. Worked example

```html
<props>
{
    track_width = { type = "size", default = "20px",  label = t("var.track_width") },
    track_height = { type = "size", default = "100px", label = t("var.track_height") },
    anim_ms = { type = "duration", default = 120, min = 0, max = 600 },
}
</props>

<template>
  <popover class="audio-popover-shell" aria-label="Audio controls">
    <column class="audio-popover">
      <slider class="audio-slider" min="0" max="100" value="{slider_value}"
              orient="vertical" onchange={onVolumeChange}/>
      <text class="audio-percent">{audio_percent_label}</text>
    </column>
  </popover>
</template>

<style>
.audio-popover-shell {
  min-width: 36px; max-width: 48px;   /* content-measured, clamped */
  transition: opacity prop(anim_ms) var(--animation-curves-bezier-standard);
}
.audio-slider { width: prop(track_width); height: prop(track_height); }
</style>
```

No manifest geometry; the user retunes track size and animation through
generated settings.

## 7. Implementation roadmap

1. **Phase 1 — landed.** `<props>` parsing + all three projections for the `size`
   type end-to-end (parser block, `StyleValue::Prop`, precedence resolver,
   reactive `props` table, derived settings schema).
2. **Phase 2 — landed.** Migrate shipped frontends as reference proofs.
3. **Phase 3 — landed.** Manifest narrowed to placement-only
   `SurfaceLayoutSection`; sizing/`display_transition`/`mesh.settings`
   deleted with no compat readers; LSP manifest schema synced.
4. **Phase 4 — partial.** Remaining component types, global persistence, and
   LSP completions/hover/diagnostics landed. Per-instance settings UI and
   in-script backend/interface props remain (§5).

No phase leaves an old config path readable (no-backward-compat rule).

CSS `prop()` references in stylesheets and static inline `style` attributes are
validated against the component declarations at compile time. Diagnostics span
the offending call, including when the same prop appears in several declarations.

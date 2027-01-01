# `.mesh` Component Syntax

A `.mesh` file is a single-file component. It combines markup, logic, styles, and translations in one place.

The syntax described here is the current MESH UI authoring model. Historical
HTML compatibility tags have been removed in favor of shell-specific
primitives.

## Renderer Contract

Renderer migration rules for plugin-authored UI live in [the .mesh renderer contract](renderer-contract.md).
The broader [Native element model](elements.md) defines built-in element families, common attributes, state, events, diagnostics, accessibility expectations, and the relationship to HTML, Qt, and Flutter.

## Previewing public styles

A layout editor can use the [composition service](../spec/01-module-system.md)
to try a scoped rule. Declare the interface and all three edit grants.
After the preview call completes, the editor can use the new generation to
confirm or cancel the change.

```luau
local layout = require("mesh.composition")
function previewFrame()
    return layout.edit(layout.profile_id, "preview", layout.generation, {
        { op = "stylesheet", css = "@example/panel::part(frame) { opacity: .8; }", append = true },
    })
end

function discardPreview()
    return layout.edit(layout.profile_id, "cancel", layout.generation)
end
```

## File structure

```xml
<props>
  <!-- typed, defaulted, localized component configuration goes here -->
</props>

<template>
  <!-- markup goes here -->
</template>

<script lang="luau">
-- Luau logic goes here
</script>

<style>
/* CSS goes here */
</style>
```

Only `<template>` is required. All other blocks are optional.

---

## `<props>`

One static Luau table with one entry per configurable value. Each entry auto-projects to three places at
once: a typed `prop(name)` reference usable anywhere in `<style>`, a reactive
`props.name` field in `<script>`, and a generated settings-UI row.

```xml
<props>
{
    width = { type = "size",  default = "fit-content", label = t("var.width") },
    density = { type = "enum",  options = {"compact", "cozy"}, default = "cozy" },
    show_pct = { type = "bool",  default = true, label = t("var.show_percent") },
    accent = { type = "token", default = "color-primary" },
    icon = { type = "icon",  default = "audio-volume-high" },
    anim_ms = { type = "duration", default = 120, min = 0, max = 1000 },
}
</props>
```

Use ordinary Luau table syntax (`=`, comma/semicolon separators, `{ ... }`
arrays and `--` comments). Values are static literals; `t("key", "fallback")`
is translation metadata and is never executed. Computed expressions and calls
are rejected. The legacy colon declarations and square-bracket arrays must be
migrated to the table form above.

`type` is required; `default`, `label`/`description` (localized), `options`
(enum), `min`/`max`/`step`/`unit`, `expose` (default `true`; `false` keeps
the prop CSS/script-only, with no settings row), and `secret` (an API key or
password: an exposed `string` without a default, masked in settings and never
shown to other modules) are optional. Supported
types: `size`, `number`/`int`, `bool`, `enum`, `string`, `color`, `token`,
`icon`, `duration` — see [component spec §3](../spec/03-components.md#3-the-props-block)
for the full type table and CSS/Lua/control mapping per type. A `token` value
such as `color-primary` or `color.primary` projects to `var(--color-primary)`.

`prop()` is not `var(--…)`: prop names are component-scoped (two components
can both declare `width` with no collision), and it is a typed reference
checked at the use site — `width: prop(density)` is a compile error.
`prop(name)` is usable anywhere `var()` is, including inside `calc()`.

Forward a live value directly with `<Badge ink={props.ink} />`. The child can
read `prop(ink)` in its styles without copying the input to a script variable
or adding a hidden binding. A direct assignment such as `props.ink = "#245c89"`
in a handler or effect also updates the styles. This works across module imports.

---

## Markup

### Tags

Use lowercase MESH UI tags for built-in shell primitives. PascalCase tags are
reserved for explicitly imported custom components.

| Tag              | Purpose                        |
| --------------- | ----------------------------- |
| `panel`          | Generic surface/container root |
| `box`            | Generic container              |
| `row`            | Horizontal layout container    |
| `column`         | Vertical layout container      |
| `grid`           | Conservative grid metadata     |
| `stack`          | Stacked layout container       |
| `text`           | Text content                   |
| `label`          | Input label                    |
| `scroll`         | Scrollable region              |
| `scroll-view`    | Semantic scrollable region     |
| `scroll-area`    | Canonical scrollable region    |
| `section`        | Semantic section container     |
| `header`         | Semantic header container      |
| `footer`         | Semantic footer container      |
| `group`          | Semantic grouped content       |
| `form-row`       | Semantic label/control row     |
| `badge`          | Compact status text            |
| `progress`       | Progress display metadata      |
| `tooltip`        | Tooltip metadata/content       |
| `avatar`         | Avatar image or icon metadata  |
| `shortcut`       | Keyboard shortcut label        |
| `button`         | Configurable clickable action  |
| `icon-button`    | Compatibility button alias     |
| `toggle-button`  | Compatibility button alias     |
| `command-button` | Compatibility button alias     |
| `link-button`    | Compatibility button alias     |
| `input`          | Text input                     |
| `textarea`       | Multiline input metadata       |
| `search`         | Search input metadata          |
| `password`       | Masked input metadata          |
| `text-input`     | Semantic text input            |
| `password-input` | Password text input            |
| `search-input`   | Search text input              |
| `number-input`   | Numeric text input             |
| `stepper`        | Numeric stepper metadata       |
| `email-input`    | Email text input               |
| `url-input`      | URL text input                 |
| `slider`         | Range input                    |
| `select`         | Static option choice control   |
| `option`         | Select option                  |
| `switch`         | Switch control                 |
| `checkbox`       | Checkbox control               |
| `radio-group`    | Exclusive radio group          |
| `radio`          | Radio choice                   |
| `segmented-control` | Configured choice group     |
| `menu`           | Roving-focus command list      |
| `menu-item`      | Menu command item              |
| `command-item`   | Command menu item              |
| `preference-row` | Configured preference row      |
| `icon`           | Icon or image asset            |
| `image`          | Image asset                    |
| `list`           | List container                 |
| `list-item`      | List item                      |
| `separator`      | Divider                        |
| `spacer`         | Flexible spacing node          |
| `surface`        | Surface composition primitive  |
| `widget`         | Widget composition primitive   |
| `tabs`           | Tab group container            |
| `tab`            | Activatable tab                |
| `accordion`      | Expandable section group       |
| `details`        | Expandable details container   |
| `popover`        | Popover container              |
| `dialog`         | Dialog container               |
| `sheet`          | Configured sheet container     |
| `empty-state`    | Empty collection content       |

HTML compatibility tags are intentionally not part of the component vocabulary.
Use classes, metadata, accessibility attributes, and component boundaries for
semantics.

Action controls use one native `button` behavior. Put visual content inside the
button, including dedicated `icon` elements:

```xml
<button onclick={toggle_audio} pressed={audio_open}>
  <icon name="audio-volume-high" />
  <text>Audio</text>
</button>
```

The compatibility action tags lower to the same button runtime. Prefer
configured `button` markup unless a future native element needs distinct focus,
event, accessibility, value, or renderer behavior.

Choice controls use shared value and change semantics. Author selects with
static child options:

```xml
<select value={language} onchange={onLanguageChange} aria-label="Language">
  <option value="en">English</option>
  <option value="sk">Slovak</option>
</select>
```

`onchange` receives the selected option value. `checkbox` and `switch` receive a
boolean checked value. `radio` values are exclusive inside `radio-group`.
Menus use `menu-item` or `command-item` children and activate through `onclick`
or `onactivate`; put icons and shortcut labels inside the item markup.

### Customizable slots

A component author can expose a bounded region to visual composition without
making the component's complete element tree editable:

```xml
<row class="start">
  <slot
    name="start"
    extension-point="mesh.navigation.item"
    mode="customizable"
  />
</row>
```

`name`, `extension-point`, and `mode` are static. A customizable slot requires
a locally unique `name`, and the module must declare the extension point in
`mesh.hosts`. Its host record can supply ordered `slots.<name>.defaults` using
public contribution references such as `@mesh/navigation-bar:launcher`.

An ordinary `<slot extension-point="…" />` remains automatic and renders the
resolved contributions in their normal order. Visual editors can only arrange
public component contributions and literal public prop values within a
customizable slot. Fixed elements, Luau, handlers, styles, and surface policy
remain source-level `.mesh` customization.

### Passing content to a component

Markup between a component's tags is handed to that component, which places
it with `<slot>`:

```xml
<!-- parent -->
<Card title={name}>
  <text>{body}</text>
  <Devices slot="detail" />
  <row slot="actions"><button onclick={save}>Save</button></row>
</Card>
```

```xml
<!-- card.mesh -->
<box class="card">
  <text>{title}</text>
  <slot />
  {#if slots.actions}<row class="bar"><slot name="actions" /></row>{/if}
  <slot name="detail"><text>{t("card.empty")}</text></slot>
</box>
```

- `<slot />` without `extension-point` is an outlet for the default slot;
  `<slot name="actions" />` is an outlet for a named one. An outlet adds no
  element: the content joins the outlet's parent element.
- `slot="name"` goes on a direct child of the component tag and must be a
  literal. Everything else between the tags, including `{#if}`/`{#for}`
  blocks, is default content.
- The content keeps the parent's scope. `{body}`, `save`, loop variables,
  imported components and the parent's `<style>` rules all work as they do
  elsewhere in the parent. Text style and custom properties are inherited
  from the place in the child where the content lands.
- In the child, `slots.actions` is `true` when the parent filled that slot and
  `nil` otherwise (`slots.default` for the default slot). It is read-only.
- Children of an outlet are its fallback, shown when the slot is not filled.
- Filling a slot the child has no outlet for is a compile error
  (`unknown_slot`). The child cannot pass values back into the content.

Container and collection elements preserve shell-native source semantics. Use
`tabs` with activatable `tab` children, and `list` with activatable
`list-item` children:

```xml
<tabs label="Debug views">
  <tab selected={current_view == 'overview'} onactivate={showOverview}>Overview</tab>
  <tab selected={current_view == 'surfaces'} onactivate={showSurfaces}>Surfaces</tab>
</tabs>

<list label="Surfaces">
  <list-item selected={is_active} onactivate={openSurface}>
    <text>{surface_id}</text>
  </list-item>
  <empty-state hidden={has_rows}>No rows</empty-state>
</list>
```

Custom component tags must be PascalCase and must be imported in the script
block before they can be used, using Luau `require(...)`:

```luau
local BatteryWidget = require("./components/battery-widget.mesh")
local VolumeBar = require("@mesh/volume-bar")
```

Local component imports resolve relative to the importing file, `@src/...`
resolves from the module's `src/` directory, module component imports resolve
through declared module dependencies. Script source is preserved unchanged.

A module can export more components than its default one. The exporter lists
them in its manifest, and the importer adds the export name to the module id:

```json
"provides": { "components": { "mixer": { "entry": "src/mixer.mesh" } } }
```

```luau
local Mixer = require("@mesh/audio/mixer")
```

The name bound by `require` must be PascalCase and used as a tag, as in
`<Mixer />`; any other `require("@scope/name/path")` loads a Luau library
file. Only exported files can be imported from another module.
The legacy `import Alias from "..."` syntax is unsupported: replace it with
`local Alias = require("...")`. It does not register an import and is invalid
Luau when executed.

Imported components are definitions, not mounted instances. Markup creates the
instance:

```xml
<VolumeBar device_id={active_device} bind:this={volume_bar} />
```

Markup attributes become public fields on the mounted instance. `bind:this`
stores a reference to that mounted instance, so the parent can use public
fields/functions such as `volume_bar.volume` and
`volume_bar.increase_volume(10)`.

Inside an imported component template, expressions and event handlers may
resolve only:
- that component's own private locals and public fields/functions
- public fields initialized by markup attributes
- built-in runtime bindings such as `t(...)`, `refs`, and `settings`

Imported components do not read parent template/script scope implicitly.

Conceptually, every built-in tag inherits the common `MeshElement` surface:
shared attributes like `class`, `id`, `ref`, `style`, accessibility metadata,
and runtime ref metrics such as `width`, `height`, and
`bounding_client_rect`. Control tags then layer on their own fields, so an
input-like tag is effectively `MeshElement` plus things like `value`,
`placeholder`, and `readonly`.

### Text interpolation

Embed dynamic values directly in element content using `{}`:

```xml
<text class="label">{active}</text>
<text class="value">{volume_label}</text>
<text>{t("greeting", { name = userName })}</text>
```

The runtime tracks the referenced variable and re-renders the text node when it changes. Do not use `:content=` — that syntax is not valid.

Braces inside an XML comment (`<!-- … -->`) or a CDATA section (`<![CDATA[ … ]]>`)
are literal: a comment is discarded, and CDATA renders as text.

Text and attribute values accept the five XML entities (`&amp;`, `&lt;`, `&gt;`,
`&quot;`, `&apos;`) and character references (`&#160;`, `&#xA0;`); any other
entity is a compile error. Whitespace written as a character reference is kept.

Tags named `mesh-root`, `mesh-expr`, `mesh-if`, `mesh-ifthen`, `mesh-else` and
`mesh-for` are reserved for the compiler's own template lowering and are
rejected in authored markup.

### Static attributes

Write static attributes as XML-style name/value pairs:

```xml
<button class="chip" title="Toggle Wi-Fi" aria-label="Toggle Wi-Fi">Wi-Fi</button>
<icon src="logo.png" alt="MESH logo" />
<input type="range" min="0" max="100" />
```

An attribute the element's contract does not declare is a compile error at the
attribute (`unsupported attribute `colour` on <text> ...`, listing the accepted
names), whether its value is static or a binding. `data-*`, `aria-*`, `bind:*`
and `on*` names are accepted on every element. See [`elements.md`](elements.md)
for each element's attributes.

### Public style parts

Expose stable styling targets on native elements with static names:

```xml
<button part="volume-button"><icon part="glyph volume-glyph" name="audio-volume-high" /></button>
```

Parts belong to the module authoring the element. Users customize them through
profile CSS such as `@mesh/navigation-bar::part(glyph) { opacity: 0.8; }` in
`settings.shell.theme.stylesheet`. Names are space-separated identifiers;
`part` accepts static strings on native elements. Renaming a public part is a
compatibility change. See [the public styling contract](../spec/04-styling.md#44-public-style-parts-and-user-stylesheets).

### Dynamic attribute binding

Use `{}` to bind an expression to runtime attribute values (`part` stays static):

```xml
<button title={volume_tooltip} aria-label={volume_aria_label}>
  <text>{volume_icon_name}</text>
</button>

<box class={active and "chip chip--on" or "chip chip--off"}>{label}</box>
```

Template expressions are Luau expressions evaluated in the same component
instance environment as the `<script lang="luau">` block. They can read public
and private script locals, call functions, use standard Luau operators, and
access loop-local bindings. The braces select a value-producing expression;
they do not create a separate DSL or restricted scripting scope.

Runtime rendering compiles template expressions as closures in the component
script chunk, so they capture script-local values and functions. Loop bindings
are supplied through a temporary locals-first function environment. Tooling and
VM-less preview paths may use static approximation, but that approximation is
not the language specification.

### Class and style directives

`class:name={condition}` adds the class `name` while the condition is truthy.
`style:property={value}` sets one inline declaration, and leaves it out
while the value is `nil` or `false`. Both combine with a static or bound
`class` / `style` on the same element.

```xml
<button
  class="chip"
  class:chip--on={active}
  class:chip--busy={pending ~= nil}
  style:background-color={swatch}
>{label}</button>
```

Directives are shorthand for one `class` / `style` binding expression, so they
are tracked and diffed like any other binding. Each `style:` value is evaluated
once per update, and the generated binding depends only on what the value reads.
Class names may contain letters, digits, `-` and `_`; style properties are
lowercase with `-`.

### Conditional and list blocks

`{#if}` renders its children while a condition is truthy, with optional
`{:else if}` and `{:else}` branches. `{#for}` repeats its children for each
item of a list; give it a `key` whenever items can be reordered, inserted or
removed, so each row keeps its identity and state. The loop variable
shadows a script local or global of the same name inside the loop body, as in
Lua.

An `<input>` or a component that follows an `{#if}` or `{#for}` under the same
parent element keeps its identity, and so its focus and typed text, when the block
switches branch or changes how many nodes it emits.

Branches of an `{#if}` share their position. A different component in the other
branch starts with its own state; the same component, or a native element, takes
over the focus, typed text, scroll offset and transitions of the one it replaces.
To keep those apart, give each its own wrapper element with an `{#if}` inside.

```xml
{#if devices and #devices > 0}
  {#for device in devices key={device.id}}
    <list-item>{device.name}</list-item>
  {/for}
{:else if scanning}
  <text>Searching…</text>
{:else}
  <empty-state>No devices</empty-state>
{/if}
```

Blocks open only between tags, and only as `{#if` or `{#for` followed by
whitespace. Any other brace starting with `#` is the Luau length operator:
`<text>{#devices}</text>`, and inside a tag every brace is an attribute
expression, so `title={#devices}` and `value={#list > 0 and #list or 0}` need
no parentheses.

#### Long lists are windowed

A `{#for}` over many items inside a scrolling container builds only the items
near the viewport. Spacer boxes stand in for the items outside the window and
preserve the full scroll extent for uniform rows. For rows of different sizes,
the shell estimates the extent of unseen rows and adjusts the spacers as it
measures them. When the first visible row stays in the window, the shell
adjusts the scroll offset to keep it in place.

Lists of 100 or more items are windowed automatically when every item is a
single root element. The shell builds the first items and measures them to
calculate the window along the scroll axis, including gaps:

```xml
<scroll class="results">
  {#for hit in hits key={hit.id}}
    <result-row>{hit.title}</result-row>
  {/for}
</scroll>
```

Use `justify-content: space-evenly` to give the leading, interior and
trailing spaces equal shares of free space. On a wrapping container,
`align-content: space-evenly` does the same between lines on the cross axis.
Both values require runtime revision 3.

A wrapping row of same-sized items (`flex-direction: row` with `flex-wrap`)
inside a vertical scroller is windowed by whole lines: the shell measures how
many items share a line, builds only the lines near the viewport, and stands
full-width spacer lines in for the rest.

A list is built in full instead, as it always was, when:

- it is under 100 items, or its body is not exactly one root element;
- it is not inside a container that scrolls on the list's axis;
- it is nested inside another `{#for}`;
- it wraps into lines but its items differ in size.

Before measurement, a long list estimates how many items cover the surface
at 16 px per item. A nonwrapping list uses the declared item size when larger.
The initial estimate is bounded to 24–240 items before overscan. Once layout
measures the scroll viewport, usually
within the same paint, it shrinks to the items the viewport shows plus
overscan. A windowed list is not keyed-patched; when its
window moves, the owning component rebuilds on the next frame.

Each item keeps the same identity wherever the window is: keyed items by
their key, unkeyed items by their ordinal. Input, slider, checked and scroll
state held by the component therefore returns when a row comes back into the
window. Hover and focus are released when a row is unbuilt, except that a
focused row stays built while it is within 256 items of the window. State kept
inside a row's own script variables is not preserved; keep it in the owning
component's variables. Built items carry `aria-setsize` and `aria-posinset`, and
the spacers are hidden from assistive technology. Nodes after the list in the
same parent are addressed by position, so their identity can shift when the
number of built items changes; keep a windowed list as its parent's only child
when siblings hold state.

To window a shorter list, or to skip the measuring frame, declare the item size:

```xml
{#for hit in hits key={hit.id} window=48 overscan=4}
```

`window` is each item's size in px along the parent's main axis (height in a
column, width in a row), excluding the parent's `gap`. `overscan` (default 3) is
how many items to keep built beyond each edge. The body must be exactly one root
element of that size, margins included.

### Retained vector drawing

`@widgets/drawing-canvas` displays a keyed list of drawing commands supplied by
ordinary Luau state. Declare it in `mesh.uses.modules` and import its default
component. Add `@mesh/drawing` as a dependency to use the optional
`@mesh/drawing/path` helpers for circular arcs and annular sectors.

```xml
<template>
  <column>
    <DrawingCanvas width="160px" height="160px"
      commands={commands} onactivate={onRegion} />
    <text>{selected}</text>
  </column>
</template>

<script lang="luau">
local DrawingCanvas = require("@widgets/drawing-canvas")
local path = require("@mesh/drawing/path")
local t = import("mesh.i18n", "t")
selected = ""
commands = {
    {
        id = "launch",
        kind = "path",
        width = 160, height = 160,
        d = path.annular_sector(50, 50, 49, 25, 20, 160),
        label = t("launcher.open"),
        style = "border: 2px solid var(--color-primary)",
    },
}

function onRegion(id, event)
    selected = id
end
</script>
```

Each command has a stable string `id`, a `kind`, a positive `width` and
`height`, and optional `x` and `y` offsets in logical pixels. Commands paint
in array order under the same stacking rules as other elements. `rect` draws
a rectangle. `path` accepts SVG path data in `d`, with an optional
`view_box` (defaults to `0 0 100 100`), `fill_rule` (`nonzero` or
`evenodd`), and `path_fill = "none"` for a stroke-only path. The other
kinds take `text`, `src` and `alt`, or `name` for text, images, and
semantic icons, respectively. Set `text_path` and optionally `view_box` to
lay out a line of shaped text along a path. An image command can also consume
a [live frame handle](../modules/backend-events.md#live-frames) through `src`.

Rectangles and paths with a nonempty `label` expose a named button to
assistive technology. Click, Enter, Space, and accessible activation call
`onactivate(id, event)`; pointer entry and exit call `onregionenter` and
`onregionleave` with the same arguments. Set `disabled = true` to disable
an action. A shape's optional `art` list paints decorative commands in the
shape's local coordinate space. Those commands move with the shape and share
its action target. Standalone text and image commands can carry content and
alternative text independently.

`style` accepts an ordinary inline stylesheet declaration list, including
references to theme tokens. Canvas regions use `--drawing-hover-fill` and
`--drawing-hover-transform` for hover and keyboard focus. The canvas clips to
its own box by default. Set `clip="false"` when effects should extend beyond
it. The component accepts up to 256 commands including nested decoration.
Each list requires unique IDs. Changes to the list use the usual retained
element identity and pixel damage tracking.

Wrap a canvas in an element with a `material` attribute to apply a fragment
effect to its rendered output. A material receives the wrapped subtree's
pixels and explicit input values. See
[programmable materials](../spec/04-styling.md#122-programmable-materials).

### Two-way binding

Use `bind:attr="variable"` to sync an element's attribute back to script
state.

```xml
<input type="text" bind:value="searchQuery" />
<input type="range" min="0" max="100" bind:value="volume" />
<input type="checkbox" bind:checked="enabled" />
```

The runtime reads the initial value from script state and writes back on
change: text inputs assign strings, sliders assign numbers, and checkboxes or
switches assign booleans. Native `<slider bind:value="volume" />`,
`<checkbox bind:checked="enabled" />`, and `<switch bind:checked="enabled" />`
use the same contract. The `input` range and checkbox forms above lower to
those native controls.

Initialize the variable in `<script>`; use a public reactive assignment such
as `searchQuery = ""` so other template readers and effects observe edits.
The target must be a variable name, not an expression, table path, or loop
item. Unsupported element/attribute pairs are compile errors. Write-back runs
before an explicit `onchange` handler, which receives the same typed value;
that handler is resolved at change time. Ordinary `value={searchQuery}`
bindings remain one-way: typing does not write the variable, but a script
write that changes the bound value replaces the typed text, so
`searchQuery = ""` clears the field, including from its own `onkeydown`.

Native element behavior is proven through shipped shell surfaces. Prefer the
semantic element that matches the workflow, but keep behavior shell-native:
`popover` for popover surfaces, `dialog` for dialog-like tools, `tabs`/`tab`
for view switching, and `list`/`list-item`/`empty-state` for bounded shell
collections. Browser form semantics, full modal traps, and rich table/tree
models are not implied by these tags.

### Component fields

Pass data into an imported component explicitly with attributes on the
component tag. Attribute names map to public fields on the mounted component
instance:

```xml
<WifiItem network_id={network.id} network_name={network.name} />
```

Inside `WifiItem`, those fields are normal public script members:

```luau
network_id = nil
network_name = ""
display_name = ""

effect(function()
  display_name = network_name
end)
```

They are the supported boundary for parent-to-child data flow. Do not document
or use a separate `self.props` table for new components.

### Component instance binding

Use `bind:this` when the parent needs the mounted child instance:

```xml
<VolumeBar bind:this={volume_bar} />
```

The bound variable references the mounted instance, not the component
definition imported with `require(...)`.

`bind:this` is a **live reference**, not a snapshot. Every component in a single
frontend surface shares one Lua realm, so the bound variable forwards straight
to the child's live state:

- **Reads see the current value.** `volume_bar.percent` reads the child's
  `percent` at call time — no per-frame copy, no staleness.
- **Calls run synchronously and return real values.**
  `local p = volume_bar.set_volume(50)` runs the child's `set_volume` in the
  same tick and returns whatever it returns.
- **Events flow child→parent.** The child's `self.<Event>` channels are exposed
  on the bound reference, so the parent can subscribe and receive synchronous
  fires:

  ```lua
  -- parent
  volume_bar.Changed:on(function(event) audio_label = event.label end)

  -- child (capture the channel where `self` is available, then fire later)
  local changed
  function init(self) changed = self.Changed end
  function onDrag() changed:fire({ label = string.format("%d%%", percent) }) end
  ```

  A subscriber runs in the parent's own scope, so assigning a public member
  from inside it (`audio_label` above) re-renders the parent's template in the
  same tick — the parent does not have to poll the child from an effect.

Only the child's **public members** and `self.<Event>` channels cross the
boundary. Host internals (`self`, `module`, `mesh`, `require`, `__mesh_*`) and
lifecycle hooks (`init`, `render`, `mount`, `unmount`) stay private to the child.

Cross-*surface* references (e.g. panel ↔ launcher) are a separate trust boundary
and remain a marshalled event bus — `bind:this` liveness is within one surface.

### JSON input

`mesh.json.decode(source)` is available in component and backend scripts without
host capability grants. It accepts at most 1 MiB of JSON text, returns ordinary
Luau values, and raises an error on malformed input or excessive nesting.
JSON null is the `mesh.json.null` sentinel, preserving object fields and array
positions. Use `pcall` when malformed external input should degrade locally.
The decoder performs no I/O; domain providers normalize decoded records into
their declared service contract.

### Event handlers

Use `on...` event attribute names with a Luau function reference in `{}`:

```xml
<button onclick={onVolumeClick}>Volume</button>
<input type="text" oninput={onSearch} />
<box onmouseenter={onHover} onmouseleave={onBlur}>...</box>
```

Handler expressions resolve actual Luau functions in the component's lexical
scope. Private functions, table members and inline closures work directly:

```xml
<button onclick={function(event) select({ id = item.id }, event) end}>Pick</button>
<button onclick={actions:select({ id = item.id })}>Pick</button>
<Child onChoose={select} />
```

An outer call such as `actions:select({ id = item.id })` is event-time sugar:
its arguments are evaluated when the event fires, then event arguments are
appended. Method calls preserve `self`. Inline closures capture the rendered
loop iteration; component state stays live. A handler expression must produce
a function or `nil` to disable an optional handler. Other values, malformed
expressions and runtime failures report local errors. Because the outer call
already runs at event time, it must not return a closure: `onkeydown={onKey(row)}`
calls `onKey(row, event)`, so write `function onKey(row, event)`, not
`function onKey(row) return function(event) … end end`. A call that returns a
function reports a local error naming this.

An attribute is a callback when its name is `on` followed by one or more ASCII
letters (`onpick`, `onChoose`); `pick={fn}`, `on_pick={fn}` and `onpick2={fn}`
are ordinary value bindings, and a value binding that produces a function is
an error naming this rule. The child declares the callback as a global of the
same name (`onpick = nil` for an optional one) and calls it; callbacks are not
declared in `<props>`, whose values are static data that settings can persist.

Callback attributes on imported components become real function-valued public
inputs. The child may invoke them directly from Luau or forward them to another
component. They retain the defining component's environment and host grants;
they are separate from JSON props and persisted preferences. Removing a callback
input restores the child's authored binding. Reloading or unmounting its owner
expires existing callbacks. Each instance admits at most 4096 live bound
callbacks; inactive cache entries are reclaimed at the limit.

Handlers receive an event object. For click handlers, that includes trigger
geometry under `event.current_target`, so a callback can position a surface
explicitly before showing it.

### Element metrics

After a surface has been laid out once, scripts can read render-derived
measurements from host-maintained state. Add `id` or `ref` to a node, then read
`refs.<name>` on the next render tick:

```xml
<box ref="volumeTrigger" onclick={onVolumeClick}>
  <text>{volume_label}</text>
</box>
```

Available fields include `width`, `height`, `left`, `top`, `right`, `bottom`,
`client_width`, `client_height`, `client_bound_rect`, `clientBoundRect`, and
`bounding_client_rect`. Runtime-generated keys are also available in
`elements`, but `refs` is the stable author-facing API.

`refs.<name>` is a **live element reference**, the closest analog to a DOM node
handle. The reference is stable across renders and its fields always report the
most recently painted layout (geometry is only known after layout, so a value
read during `render` reflects the previous committed frame — the same rule as
reading layout inside a DOM effect). `refs.<name>.present` (alias `exists`)
reports whether the element is in the current tree, so a script can guard a
conditionally rendered node.

Live references also expose **imperative methods** that act on the real widget
node — both `refs.x:focus()` (method) and `refs.x.focus()` (plain) call styles
work:

```lua
function onSearchOpen()
    if refs.search_input.present then
        refs.search_input:focus()   -- move keyboard focus to the input
    end
end

function onSearchClose()
    refs.search_input:blur()        -- release focus if this element holds it
end

function onSelectResult()
    refs.active_result:scroll_into_view()  -- smoothly reveal the row
end

function onResetList()
    refs.result_list:scroll_to(0)          -- jump the scroll container to the top
end

function onSmoothReveal()
    refs.result_list:scroll_to(0, { smooth = true, duration = 300 })
end
```

| Method                  | Effect                                                          |
| ---------------------- | ------------------------------------------------------------- |
| `:focus()`              | Routes through the canonical focus path (fires `onfocus`). An element the next frame will show, such as one the same handler just unhid, takes focus once that frame paints; keys typed meanwhile (up to 300 ms) reach it in order, except the text of the key press whose handler asked for focus. |
| `:blur()`               | Clears focus if this element currently holds it (fires `onblur`). |
| `:click()`              | Synthesizes a click on the node through the real dispatch path (fires `onclick`, or activation handlers for menu/list items). A switch or checkbox toggles, a radio or option is picked, and `onchange` fires; a popover trigger without its own `onclick` toggles its popover. |
| `:scroll_into_view()`   | Smoothly scrolls each scrollable ancestor just enough to reveal the element (CSS "nearest" alignment; handles nested scroll regions). |
| `:scroll_to(top[,left])`| Sets this element's own scroll offset (DOM `element.scrollTop`), clamped to its scrollable range; omitted axes stay put. |
| `:set_value(text)`      | Sets an input's text (DOM `input.value = ...`); does not fire `oninput`/`onchange`. Equivalent to `refs.x.value = text`. |

Both scroll methods accept a trailing **options table** `{ smooth = true,
duration = <ms> }` (DOM `behavior: "smooth"`). `scroll_into_view` is smooth by
default; pass `{ smooth = false }` for an immediate reveal. `scroll_to` remains
immediate by default and opts into easing with `{ smooth = true }`. A later
instant scroll on the same container cancels the animation. You can call
`:scroll_into_view()` in the same handler that adds or shows a row. The
last pending request gets one attempt after layout. A missing or hidden
row does not keep a request alive.

Scroll position and extent are readable live on the reference:
`refs.x.scroll_top` / `scroll_left` (current offset), `refs.x.scroll_height` /
`scroll_width` (full content size), and `refs.x.max_scroll_top` /
`max_scroll_left` (the clamp bounds).

On input-like elements `refs.x.value` is the **live editable text** (DOM
`input.value`) — readable and assignable. A component imported from another
module sees only its own module's elements, and the surface that imports it
cannot read the text of its password inputs. Reads reflect the latest paint;
`refs.x.value = "..."` (or `:set_value(...)`) updates the stored text without
firing input events. Every other field is read-only; assigning to it errors.

Method calls are queued and applied by the shell right after the handler
returns, so they compose with the handler's other state changes in one frame.
A handler run by input dispatch, such as an input's own `onkeydown`, has its
calls applied when that dispatch finishes.

Common event attributes:

| Attribute      | Fires when                 |
| ------------- | ------------------------- |
| `onclick`      | element is clicked         |
| `onauxdown` | non-primary press on a hit target, without activation or drag capture. Read `event.pointer.button` for right (`0x111`) or middle (`0x112`) |
| `onpointerdown` | primary pointer button pressed on the element |
| `onpresswithin` | primary button pressed anywhere inside the element, on any descendant or in a popover it declares; `onpointerdown` reaches only the innermost target |
| `onpointermove` | pointer moves while the pressed element holds capture |
| `onpointerup`   | primary pointer button released, including outside the pressed element |
| `oninput`      | input value changes        |
| `onchange`     | input value commits        |
| `onkeydown`    | key pressed while focused  |
| `onkeyup`      | key released while focused |
| `onfocus`      | element gains focus        |
| `onblur`       | element loses focus        |
| `ondismiss`    | user interacts outside the element while its `light-dismiss` is true ([elements](elements.md#light-dismiss)) |
| `onmouseenter` | pointer enters element     |
| `onmouseleave` | pointer leaves element     |
| `onscroll`     | wheel/scroll over element; `event.delta.y` is positive when scrolling up; touchpad motion arrives in wheel-sized steps unless the element handles `ontwofingerscroll`. A scroll region inside the element takes the motion first; the handler runs once that region cannot scroll further in that direction |
| `ontwofingerscroll` | two-finger trackpad pan |
| `onswipe`      | trackpad swipe lifecycle   |
| `onpinch`      | trackpad pinch lifecycle   |
| `onhold`       | trackpad hold lifecycle    |
| `ontouchstart` | touchscreen contact begins |
| `ontouchmove`  | touchscreen contact moves  |
| `ontouchend`   | touchscreen contact ends   |
| `ontouchcancel`| compositor cancels contacts |
| `ontap`        | short single-touch tap     |
| `ondoubletap`  | second nearby tap          |
| `onlongpress`  | touch held for 500 ms      |

Do not use `@click=` or `:on*=` — those are not valid MESH syntax.

Pointer drag handlers receive `event.pointer = { x, y }` in logical surface
pixels, `event.current` and `event.current_target` geometry, and the primary
button code. `onpointerdown` opts an element into press hit testing; moves and
release stay with that target through resizing and movement outside its bounds.
Capture ends on release or target removal. Native sliders and scrollbars retain
their built-in drag behavior.

#### Gesture and touch payloads

Gesture handlers use the same `event.pointer`, `event.surface`, `event.current`,
and `event.current_target` geometry as pointer handlers. Trackpad gestures keep
the node hit at gesture start as their target until the gesture ends.

```luau
function onSwipe(event)
  if event.phase == "end" and event.fingers == 3 then
    mesh.log.info(event.direction .. " at " .. event.velocity.x)
  end
end

function onPinch(event)
  if event.phase == "move" then
    zoom = event.scale       -- relative to gesture start; 1.0 is unchanged
    angle = event.rotation   -- degrees
  end
end
```

| Handler | Additional payload fields |
| ------- | ------------------------- |
| `ontwofingerscroll` | `type`, `delta = { x, y }` |
| `onswipe` | `phase` (`start`, `move`, `end`), `fingers`, `delta`, `total_delta`, and on end `direction`, `velocity`, `duration`, `cancelled` |
| `onpinch` | `phase`, `fingers`, `delta`, `total_delta`, `scale`, `rotation`, `cancelled` |
| `onhold` | `phase`, `fingers`, `duration`, `cancelled` |

Raw touchscreen handlers capture the deepest opted-in node at touch-down and
keep that target for the contact lifetime. `event.touch` is the changed
`{ id, x, y }` point; `event.touches` is the sorted array of contacts still
active after the event; `event.changed_touches` contains changed points; and
`event.cancelled` distinguishes cancellation. Coordinates are logical surface
pixels.

```xml
<button
  onclick={openItem}
  ontap={showTouchFeedback}
  ondoubletap={openDetails}
  onlongpress={openContextMenu}>
  Open
</button>
```

`ontap`, `ondoubletap`, and `onlongpress` add `duration` (seconds),
`tap_count`, `synthesized = true`, and `touch = { id, x, y }`. A tap is one
contact released before the 500 ms long-press threshold without moving more
than 12 logical pixels. Two
taps on the same target within 350 ms and 12 pixels also fire `ondoubletap` on
the second tap. A stationary contact fires `onlongpress` after 500 ms and does
not subsequently fire a tap.

Every recognized tap also synthesizes the normal `onclick`/activation path
with `event.synthesized_from == "touch"`. Existing buttons therefore work on
touchscreens without adding `ontap`; declaring `ontap` is only needed for
touch-specific behavior. If no gesture handler is registered, two-finger input
keeps native scrolling and other gesture events are ignored.

### Keyboard focus and traversal

- A text input after an `{#if}` or `{#for}` in the same container retains focus as the block adds or removes siblings. A search field can follow its results without a wrapper.
- `Tab` and `Shift+Tab` move through the final rendered visual order by default.
- `tabindex` is supported as an override path for keyboard traversal.
- `tabindex="0"` keeps an element in normal traversal, positive values sort before visual-order defaults, and `tabindex="-1"` keeps the element pointer/script focusable but removes it from normal `Tab` traversal.
- `autofocus` marks where focus starts when the enclosing surface, dialog, sheet or popover opens. Without it, focus starts at the first editable text field, else the first `Tab` stop; `autofocus="false"` on a dialog, sheet or popover keeps focus where it was ([10 §3](../spec/10-keyboard.md#3-surface-keyboard-policy-keyboard_mode)).
- Keyboard focus is visible by default: the platform draws a `:focus-visible` outline beneath all styles. Restyle it with `outline`, or remove it with `outline: none` ([04](../spec/04-styling.md)).
- `onkeydown` and `onkeyup` fire only for the currently focused element. They are not surface-global handlers.
- Focused-surface shortcuts are configured separately through surface settings and only run while that surface owns keyboard focus.

Keyboard event handlers receive the pressed key plus modifier state:

```lua
function onKeyDown(event)
  if event.key == "Enter" and event.modifiers.shift then
    mesh.log.info("shift-enter on " .. (event.current.key or "unknown"))
  end
end
```

### Selectable text

- `selectable="true"` opts a `text` node into passive pointer selection.
- The highlight uses the resolved `--color-selection-background` and `--color-selection-foreground` theme tokens.
- Selection is currently bounded to that text node. MESH does not yet support document-style selection that spans multiple text nodes or containers.
- `Ctrl+C` copies the current selection when the surface is receiving keyboard input.
- Use this for status copy, proof surfaces, and read-only text such as the shipped navigation-bar status line. It does not make the element editable.

```xml
<text class="status-copy" selectable="true">
  {status_line}
</text>
```

### Accessibility attributes

Always include accessibility attributes where they add meaning. MESH treats these as first-class:

```xml
<button
  title="Open audio controls"
  aria-label="Open audio controls"
  aria-pressed="{isMuted}"
  onclick={onVolumeClick}
>
  <text aria-hidden="true">{volume_icon_name}</text>
  <text class="volume-value">{volume_label}</text>
</button>
```

`title` provides a tooltip and the element's accessible description, never its name. Name a control that shows no text with `aria-label`; visible text wins over it. See [09 §1](../spec/09-accessibility.md#1-the-semantic-tree).

---

## Script block

Logic lives in the `<script lang="luau">` block. Non-local variables declared
here are public reactive component members; their template bindings update when
they change. Element attributes and text patch in place when all readers of a
changed member are recorded bindings. Direct service-field reads and function
calls in element bindings also patch in place. Keyed loop bodies preserve
iteration locals for patches. Fixed-shape native keyed lists patch changed
items after checking that the ordered unique string/numeric keys are unchanged;
key, order or length changes reconcile the template. Binding targets are indexed
until the template rebuilds. Plain item-field keys reuse validation when those
fields are unchanged; collection snapshots still require item comparisons.
Event handlers in the body
are re-bound to the patched item, so `onclick={pick(item.id)}` acts on its
current value. Nested control flow, child components and two-way bindings
inside these loops still rebuild. Writes made by input handlers patch the
same way once the event has been dispatched. Outside loops, one-way component
props also patch in place, including when a component forwards a value to
another component. Structural conditions and unkeyed loops use template
evaluation and retained diffing. Calls
conservatively invalidate on public writes because a helper can capture state.
`local` variables and functions stay private to the script.

```xml
<script lang="luau">
active = "Dashboard"
volume = 42
local audio = require("mesh.audio@>=1.0")

function onVolumeClick(event)
  audio.toggle_mute()
end

effect(function(self)
  self.storage.last_volume = volume
end)
</script>
```

`local` variables and functions are private to the component. Non-local
variables and functions are public fields/functions on the mounted component
instance. `self.meta` and `self.storage` are runtime-provided current-instance
context; external dependencies still come from `require(...)`.

Runtime errors name the component file and its line. A script error reads
`@mesh/settings/src/components/prefs-page.mesh:689: attempt to index nil`:
the module id, the path inside the module, and the `.mesh` line, counted from
the top of the file rather than from `<script>`. A failing template expression
reports the line and column of its `{…}` in the same file, with the expression
text in the diagnostic; when it fails inside a script function it called, that
function's line follows.

### JavaScript and TypeScript

Use `lang="js"` or `lang="ts"` on a frontend component script. The full
spellings `javascript` and `typescript` also work. Each instance has its own
QuickJS runtime. TypeScript supports erasable type syntax through SWC. The
template uses ordinary MESH expressions and reads a JSON snapshot named
`model`. Input handlers call the script's synchronous `dispatch` function
with JSON arguments. Returning from a successful call publishes the new
snapshot and updates bindings. A literal `</script>` ends a JS or TS block.
Use `<\/script>` to include that text inside a JavaScript string. The VS Code
grammar selects JavaScript or TypeScript highlighting, and the MESH document
formatter preserves the script body, including multiline string whitespace.

```xml
<template>
    <button onclick={dispatch(1)}>{model.count}</button>
</template>
<script lang="ts">
const model = { count: 0 };
function dispatch(step: number) {
    model.count += step;
}
</script>
```

For state that should survive a clean unmount, declare both lifecycle hooks.
Return a JSON value from `saveState()`. On a later mount of the same instance,
`restoreState(saved)` receives that value after the script initializes its
model. A first mount uses the initial model. Both hooks run synchronously
within the component callback budget. A failed restore leaves the previous
save available for a later mount.

```js
function saveState() { return model.count; }
function restoreState(saved) {
    if (Number.isSafeInteger(saved)) model.count = saved;
}
```

Read effective component inputs through `mesh.props`. Each snapshot is
immutable. Read it again in `onUpdate()` to pick up changes from a parent or
from Settings. An unset prop reads as `undefined`. Templates can also read
props and translated labels directly or pass them to `dispatch`.

```xml
<props>{ count = { type = "number", default = 0 } }</props>
<template><text>{model.doubled}</text></template>
<script lang="js">
const model = { doubled: 2 * mesh.props.count };
function onUpdate() { model.doubled = 2 * mesh.props.count; }
</script>
```

Services and timers go through the frozen `mesh` global. `mesh.use` takes a
quoted string or a template literal without substitutions. Call it directly
on the global `mesh`. Whitespace and comments between tokens are fine.
The module must declare the interface and its capabilities. The view's state fields update in
place before the optional `onUpdate()` hook runs. Methods take the contract's
positional arguments and return a request id; declare `onResult(id, result)` to
receive the outcome. `view.on(event, handler)` subscribes to an event.
`mesh.after(ms, fn)` and `mesh.every(ms, fn)` schedule timers (`every` needs at
least 16 ms), and `mesh.cancel(id)` stops a timer or a subscription. Calls,
timers and subscriptions take effect after the current callback returns, and
every callback must return synchronously.

```xml
<template>
    <button onclick={dispatch("toggle")}>{model.title} {model.time}</button>
</template>
<script lang="ts">
const media = mesh.use("mesh.media@>=1.0");
const snapshot = () => ({ title: media.title, time: Math.floor(media.position) });
let model = snapshot();
mesh.every(1000, () => { model = snapshot(); });
function onUpdate() { model = snapshot(); }
function dispatch(action: "toggle") { media.play_pause(); }
</script>
```

For editor types, run `mesh-shell types --target typescript --out types` and
include `types/mesh.d.ts` with the `<interface>.d.ts` files the component uses.
`@widgets/media-pill` is a complete example. Storage beyond `saveState`, host
APIs such as `mesh.exec`, and backend providers remain Luau-only.

### Receiving service data

From runtime revision 6 a Luau component can use
`mesh.service.has_capability("service.capture.control")` to decide whether
to offer an optional action. It checks this module's exact grant. Also check
the provider's availability and handle the result of the call.

Service data is produced by backend modules, routed by the core, and exposed
to frontend scripts as raw payload. Frontends should derive display state
locally in their own script code. Every required state field has a contract
`default`, which the proxy reads before the provider's first publication and
when no provider is installed, so read fields directly: `audio.percent`, not
`audio.percent or 0`. Check `available` to tell real data from the default.
An interface the manifest lists under `uses.optionalInterfaces` is required
directly, without `pcall`: with no provider its proxy reads `available = false`.
Only fields typed `T?` can read nil ([01 §4](../spec/01-module-system.md#4-interfaces)).

```xml
<script lang="luau">
local audio = require("mesh.audio@>=1.0")

local function volumeIcon()
  local audio_percent = audio.percent
  if audio.muted or audio_percent == 0 then
    return "audio-volume-muted"
  elseif audio_percent < 34 then
    return "audio-volume-low"
  elseif audio_percent < 67 then
    return "audio-volume-medium"
  else
    return "audio-volume-high"
  end
end
</script>
<template>
  <row title={string.format("Volume %d%%", audio.percent)}>
    <icon name={volumeIcon()} />
    <text>{string.format("%d%%", audio.percent)}</text>
  </row>
</template>
```

Expressions and lexical helpers derive presentation directly from service
fields. The runtime records those field reads and patches the element bindings
when they change. The script body runs once as setup. Use template expressions
and lexical helpers for derived presentation; `render(self)` is no longer
scheduled and produces a migration diagnostic.

Use `computed(fn)` for a value derived from other state. It is read, not run:

```luau
local catalog = computed(function()
    local rows = {}
    for _, app in apps.installed do rows[#rows + 1] = row(app) end
    return rows
end)

filtered = computed(function()
    local list = {}
    for _, entry in catalog() do
        if query == "" or string.find(entry.key, query, 1, true) then
            list[#list + 1] = entry.row
        end
    end
    return list
end)
```

A `local` computed is called to read it (`catalog()`). A computed stored in a
global reads as its value: the template writes `{#filtered}` and
`{#for app in filtered}`, a script reads `filtered[1]`, and a `bind:this`
parent sees the list. Assigning to that global again is an error; change what
the computed reads instead. A placeholder assigned before it in the same script
(`filtered = {}`) is replaced, but is not needed.

A computed runs the first time it is read, which for a global is when setup
finishes, so it may read globals declared after it. Afterwards it runs again
only when it is read and something it read changed: a global read by name, a
service field, `props`, `settings`, the locale, a storage key or another
computed. A write to a global is seen by the next read, even in the same
handler; an in-place edit of a table global is seen once the handler returns.
When the new result equals the previous one as data, the previous value is
kept and nothing that read it runs again or patches. A template binding that
reads a computed global is patched like one that reads any other global.

A computed must not write state; use `effect` for that. An error in a computed
is reported with the computed's name, file and line; the global keeps its last
value, a script that reads it gets the error, and it runs again when its inputs
change. A computed that reads itself, directly or through others, fails with
"computed a reads itself through b -> a". Template helper functions remain the
right tool for cheap formatting; use `computed` for lists and anything read more
than once. A component may create up to 256 computeds; create them at setup.

For a list that changes in handlers, create a local `mesh.collection` at
setup. Its `:values()` returns a deeply frozen snapshot. Reading it in a
computed or effect registers a dependency. Each collection uses one of
the component's 256 computed slots.

```luau
local queue = mesh.collection({{ id = "a", done = false }})
rows = computed(function() return queue:values() end)
function add(id)
    queue:append({ id = id, done = false })
end
function completeFirst()
    queue:edit(function(draft)
        draft[1].done = true
    end)
end
```

`:remove(index)` returns the removed item, `:move(from, to)` moves it to the
given final position and `:replace(items)` replaces the array. Indices start at
1. An edit commits a copy only after the callback returns successfully and
the collection is unchanged since the draft was made. A retained draft cannot
mutate the published snapshot. Use dense arrays, string-keyed records, finite
numbers, booleans and strings, up to 16,384 values including tables and 32
levels below the root. Writing a collection inside a computed raises an error.

Use `effect(fn)` for reactive side effects. Effects run after setup and when
an input they observed changes: a global they read by name, a service field,
`props`, `settings`, or a storage key. A table global counts as changed when it
is replaced or edited in place (a field, a nested field, an appended item),
whether a handler, a task or another effect wrote it; an effect's own writes do
not re-run it. An effect observes what its last run read: one that returns before
reading `media.position` does not re-run when the position changes, so read what
must be followed before any early return. Three things are not observed:

- `local` variables. State that another effect or the template must react to
  is a global.
- A replaced table that the effect reaches only through an alias taken
  earlier (`local rows_alias = rows` at setup). The alias still points at the
  old table; in-place edits to it do re-run the effect. Read the global by
  name inside the effect.
- Values that are not data. Tables are compared by their content as data, so
  a change to a function or userdata field alone is not seen.

Two effects that keep rewriting each other's inputs stop with a "did not
settle within eight rounds" error. Props and settings use conservative
invalidation. When a parent or a settings
change publishes new props, effects rerun before the component's template is
built, so values they derive render in the same frame; the first run already sees
the parent's values. Return a cleanup function to
release resources before the next run and on reload or unmount. The returned
handle supports `handle:cancel()`, which runs cleanup once. Effects run in
registration order with bounded settling and a callback budget; one failing
effect does not stop independent effects. Timed work uses `task.every`,
`task.delay` or `task.spawn` to write public state explicitly.

For pointer-driven handlers like `onclick`, the callback also receives an
event table with:

```lua
event.pointer.x
event.pointer.y
event.pointer.button
event.current_target.bounds.left
event.current_target.bounds.bottom
event.current_target.position.margin_left
event.current_target.position.margin_top
```

Pointer coordinates, deltas, bounds and element geometry (in events, `refs`
and `elements`) are CSS pixels: the unit styles are written in. Under a shell
scale other than 100 % (`shell.fonts.shell_scale`) a CSS pixel spans more than
one surface pixel, so `left = start + event.pointer.x - drag_x` keeps a dragged
box under the pointer; `refs.x:scroll_to` and `mesh.shell.position_surface`
take CSS pixels too. `event.pointer.button` is the
Linux input-event code (`0x110` is the primary/left button); MESH activation
remains primary-button-only.

Inline `<popover>` nodes should normally be authored inside the trigger's
component and anchored declaratively:

```xml
<button ref="theme-button" onpointerenter={openTheme}>Theme</button>
<popover open={theme_open} anchor-ref="theme-button" anchor="bottom" gravity="bottom">
  <menu aria-label="Theme choices">...</menu>
</popover>
```

Open hover menus with the default `grab="hover"` behavior. Hover popovers cannot
take an `xdg_popup` grab because the compositor requires a recent click serial;
the shell hover bridge owns dismissal as the pointer crosses from trigger to
popup. Use `grab="click"` only for click-open popovers that should dismiss on
outside click through the compositor grab (a `hyprland_focus_grab_v1` on
Hyprland; see the [elements guide](elements.md)).

Popover promotion assumes the same compositor boundary as the rest of the MESH
Wayland shell: `wlr-layer-shell-v1` plus `xdg_popup` support through
layer-shell `get_popup`. wlroots-family compositors, KDE, and Hyprland are in
scope; GNOME's lack of stable layer-shell support is a non-goal for this path.

### Shell requests

`mesh.shell` asks the shell to act on surfaces. Every function needs the
module's `shell.surface` capability; arguments and the capability are checked
at the call, which raises an error on failure.

| Call | Effect |
| --- | --- |
| `mesh.shell.show_surface(id)` / `hide_surface(id)` / `toggle_surface(id)` | Show, hide or toggle a surface. |
| `mesh.shell.activate_popover(id, event?, { focus = bool }?)` | Open a popover surface anchored to the element in `event`. Same as `mesh.popover.activate`. |
| `mesh.shell.hide_popover(id, { defer = bool }?)` | Hide a popover surface; `defer` waits out the shell hover bridge. Same as `mesh.popover.hide`. |
| `mesh.shell.set_surface_role(id, "layer" \| "window")` / `toggle_surface_role(id)` | Move a promotable surface between shell chrome and a window. |
| `mesh.shell.promote_widget(id, node_key)` / `demote_widget(id, node_key)` / `set_widget_role(id, node_key, role)` | Promote an embedded widget to its own window, or dock it back. |
| `mesh.shell.position_surface(id, margin_top, margin_left)` | Move a surface; margins are whole pixels. |

For a local event, declare a schema before the first use of the channel.

```luau
local selected = module.event("Selected", { id = "int", tags = "string[]?" })
local off = selected:on(function(event) selectedId = event.id end)
module.events.Selected:fire({ id = 42 })
off()
```

`module.event` accepts a PascalCase name and up to 128 fields using the
interface primitive types or `Result`, with optional `[]` and `?` suffixes.
`:fire` and `:emit` validate every field and reject unknown keys before
delivering a frozen copy. The channel belongs to this component instance.
Existing `module.events.Name` channels created without a schema remain
untyped. Use a declared interface event for communication across modules.

`mesh.events.publish` is for broadcasting to other modules. Publishing a
retired `shell.*` channel such as `shell.show-surface` raises an error that
names the `mesh.shell` replacement, and publishing a service method such as
`mesh.theme.set_theme` raises an error that names the proxy call
(`require("mesh.theme").set_theme(...)`). Service calls go through the proxy
only.

### Missing `mesh` members

Reading a member that is not on the top-level `mesh` table raises at the
access, naming the member, the script file and line, and the members that do
exist (`mesh.sheel does not exist (members: ... shell ...)`). To probe an
optional member, such as one gated by a capability, use `rawget(mesh, "name")`,
which returns `nil` instead of raising.

### Timers and tasks

The `task` library schedules work on the component instance. Delays are in
milliseconds.

| Call | Effect |
| --- | --- |
| `task.now()` | Read Unix wall time in seconds including the fractional second, also in a backend. The test clock drives it. Clock corrections can move it backwards. Use `task.delay` for deadlines. Requires runtime revision 6. |
| `task.delay(ms, fn)` | Run `fn` once, `ms` from now. Returns a handle. |
| `task.every(ms, fn, { align = "second" \| "minute" }?)` | Run `fn` every `ms`, first `ms` from now. With `align`, the first run is at the next wall-clock second or minute and later runs land on boundaries at least `ms` apart. Returns a handle. |
| `task.spawn(fn, ...)` | Run `fn(...)` as a task now, until it finishes, sleeps or awaits. Returns a handle while it is suspended, otherwise `nil`. |
| `task.job(fn, ...)` | Queue `fn(report, ...)` for the next dispatch and return a handle with `:poll()`. |
| `task.sleep(ms)` | Suspend a coroutine started by `task.spawn`, `task.job` or `task.delay`. Even a zero delay waits for the next dispatch. |
| `ticket:await()` | Inside a task coroutine, suspend the task until the service call completes, then return its snapshot (`done`, `status`, `result`). Elsewhere it returns the current snapshot without waiting, like `ticket:poll()`. |
| `handle:cancel()` / `task.cancel(handle)` | Drop a pending task. Returns whether it was still pending. |

`handle:pending()` reports whether a task is queued or parked on a call.
`handle:cancelled()` records a successful explicit cancellation. Reload and
unmount drop pending tasks and subscriptions. Cancelling an awaiter leaves
any already submitted operation to finish.

```luau
local job = task.job(function(report, items)
    local count = 0
    for i, item in items do
        if item.done then count += 1 end
        if i % 100 == 0 then
            report(i / #items, "Counting")
            task.sleep(0)
        end
    end
    return count
end, rows)
function refresh()
    local snapshot = job:poll()
    progress = snapshot.progress
    if snapshot.status == "completed" then total = snapshot.result end
end
```

A job retains only the latest progress fraction (0 to 1) and optional message
(up to 256 bytes). Its status is `queued`, `running`, `completed`, `failed` or
`cancelled`. A terminal snapshot has `done = true`. Success records the first
return value as `result`, and failure reports `error` alongside the ordinary
task diagnostic. Polling reads a snapshot without scheduling a redraw.

A repeating task replaces a hand-written `while true do task.sleep(...)` loop.
A run that raises is reported as a handler error and the next run still
happens, so one bad tick cannot freeze a clock. The interval must be at least
16 ms. An unaligned task keeps a fixed rate; after a stall longer than its
interval it runs once and resumes one interval later rather than catching up.
Inside the callback `task.sleep` is unavailable; cancel the handle to stop it,
including from inside the callback.

```lua
local function tick()
    clock = mesh.locale.format_time(os.time())
end
tick()
task.every(60000, tick, { align = "minute" })
```

A service call's result is kept while its ticket is reachable, so `poll()` and
`await()` can read it any number of times. Discarding the ticket releases the
result; a call whose ticket is discarded before it completes has its result
dropped on arrival.

```lua
local refresh = nil

function onQueryChanged()
    if refresh then refresh:cancel() end
    refresh = task.delay(150, function()
        refresh = nil
        run_search()
    end)
end
```

Tasks run like event handlers: with the same execution budget, and with state
changes and published events applied afterwards. Scheduling and cancelling stay
inside the script, so neither reaches the shell. Pending tasks belong to the
instance and are dropped when it unmounts or reloads. A delay must be a
finite number between 0 and 24 hours, and one instance may have at most 256
pending tasks (a `task.every` counts once however often it runs); anything
else raises an error at the call. An error inside a
task is reported as a handler error and does not stop other due tasks.
The removed `shell.schedule-handler` and `shell.cancel-handler` channels now
raise an error that points to `task.delay`.

```lua
local audio = require("mesh.audio")

function onReset()
    task.spawn(function()
        local done = audio:set_volume("default", 50):await()
        if done.status ~= "ok" then
            reset_error = done.result and done.result.error or done.status
        end
    end)
end
```

A task awaiting a call has no deadline, so it costs no wakeups; the call's
completion makes it due. One call can be awaited by one task at a time.

### Hover intent

Hover-opened popovers do not need a timer in script. Give the `<popover>`
`open-on="hover"` and the core disclosure controller opens it when the pointer
enters its `anchor-ref` trigger and closes it 400 ms after the pointer has left
both trigger and popup. See
[Popover disclosure](elements.md#popover-disclosure).

---

## Style block

Write the supported MESH practical shell CSS subset. See
[`docs/css-coverage.md`](../css-coverage.md) for the complete property and
unsupported-feature contract. Use `var(--...)` to reference theme design
values and local custom properties in supported declarations. Root theme values
use names such as `var(--color-surface)`. Module-scoped theme values use the
module's semantic variable names, for example `var(--weather-color-sunny)`.
Doctor and the LSP warn about literal colours in `<style>` declarations. For
a deliberately fixed colour, append `/* mesh-allow-literal */` after its
semicolon on the same line; modules that deliberately ignore themes declare
`mesh.theme.independent: true`. `transparent` and `currentColor` are exempt.
See [theme coherence](../spec/04-styling.md#7-theme-coherence-enforcement).

For example:

```css
<style>
.nav-shell {
    --surface: var(--color-surface);
    background: var(--surface);
    color: var(--color-on-surface);
    padding: var(--spacing-md);
    border: 1px solid var(--color-outline);
    display: flex;
    flex: 1 1 auto;
    overflow: hidden;
    transition: background-color var(--animation-duration-short) var(--animation-curves-bezier-standard);
    animation: pulse var(--animation-duration-fast) var(--animation-curves-bezier-standard);
}

.chip {
    border-radius: var(--radius-full);
    background: var(--color-surface-container);
    font-size: var(--typography-size-sm);
}
</style>
```

Container queries are supported:

```css
@container (max-width: 760px) {
  .label {
    display: none;
  }
}
```

Context rules gate styles on where the component was placed, so a widget
needs no `side` or `vertical` prop to restate it:

```css
.row { flex-direction: row; }
@context (orientation: vertical) {
  .row { flex-direction: column; }
}
@context (edge: right) {
  .panel { align-self: flex-end; }
}
```

The surface publishes `edge` (`top`, `bottom`, `left`, `right`, or `none` for a
window) and `orientation` (`horizontal` or `vertical`); everything inside
inherits them, with the theme's, the user's and the layout's `density`, `form`,
`glyphs`, `motion` and `content`. Terms join with `and` only, an unknown key or value is a
compile error, and `@context` nests with `@container`. The keys and their
values are listed in [04 §2.1](../spec/04-styling.md#21-semantic-token-contract);
matching is described in
[04 §6.1](../spec/04-styling.md#context-rules-context).

`priority` marks optional content, so a component needs no rule per place it
may land in:

```html
<text>{time}</text>
<text priority="useful">{weekday}</text>
<text priority="detail">{date}</text>
```

An element above the content budget of where it sits (`essential` in a glyph
slot or a compact bar, `useful` at regular size, `detail` in an expanded panel)
is left out of layout, paint and the semantic tree. `text-transform` and
`font-feature-settings` are inherited text properties; pair them with the
`--typography-label-transform` and `--typography-numeric-features` tokens so a
design language decides the label case and figure style. Widths can follow the
font (`max-width: 60ch`); see [font metrics and spacing](../spec/06-fonts.md#31-metrics-measures-and-spacing).

Transitions currently interpolate `background-color`, `border-color` (each
side separately, including `border-<side>-color`), `border-radius`, `border-width`, `color`, `opacity`, `width`, `height`,
`padding`, `margin`, and `transform`. On an `icon`, numeric axis values such
as `--icon-fill` can also transition. See [icon axes](../spec/05-icons.md#7-variable-axes--style-tokens).
`transition-timing-function` accepts the standard easing keywords plus
`cubic-bezier(...)`, `steps(...)` and `spring(<stiffness>, <damping>[, <mass>])`.
A spring is released from rest; its motion until it settles within 0.1% is
stretched over the duration, and an underdamped one (`damping² <
4·stiffness·mass`) overshoots before settling. `transform` parses
`translate(...)`, `scale(...)`, `rotate(...)`, `skew(...)`, `skewX(...)` and
`skewY(...)`; paint, clipping and hit-testing share one affine matrix. The
functions compose in a fixed order regardless of how they are written:
translation, then rotation, skew and scale about `transform-origin`. Repeated
functions accumulate. A negative scale mirrors the element about that origin
(`scaleY(-1)` flips it upside down); a scale of zero paints nothing. A child skewed opposite to an `overflow: hidden` parent
about the same centre stays upright while clipped to the parent's
parallelogram.

Colors mix in sRGB unless the element sets `color-interpolation-method`:
`in oklab` for even steps, or `in oklch` to keep colors vivid while the hue
turns. Gradients take the method themselves:
`linear-gradient(in oklch, var(--color-primary), var(--color-tertiary))`. See
[color interpolation](../spec/04-styling.md#125-color-interpolation-color-interpolation-method).

Hiding and showing a surface quickly is safe to animate with transitions: they
reverse from the pose on screen. Entrance keyframes play on a real open only,
and override the exit transition while they are in effect; give the exit style
`animation: none` when it must fade during the entrance.

Component `<style>` selectors are scoped to their module: they match only
nodes that module's own templates authored, never a host's, an imported
module's or a sibling contribution's. Within one module every component file
shares the rules, so prefix internal classes with a component name (for
example `.glass-status-battery`) instead of reusing generic names such as
`.pill`. Adding selector atoms does not increase priority: MESH applies
matching rules in source order without CSS specificity. A popup promoted from
this tree keeps the same rules. See the
[stylesheet boundary](../spec/04-styling.md#61-selector-support--cascade-order).

Descendant and child combinators restyle elements from an ancestor's state
or class, scoped the same way: both sides match only the module's own nodes.

```css
.card:hover .card-title { color: var(--color-primary); }
.menu.open > .menu-item { opacity: 1; }
```

Sibling combinators and `:has()` are rejected.

Theme-driven component defaults resolve before local stylesheet rules. The
effective order is documented in [`../spec/04-styling.md`](../spec/04-styling.md).

A native control's look is styled on its parts, with states on the host:

```css
.volume::track { height: 6px; }
.volume::fill { background-color: var(--glass-indicator); }
slider:active::thumb { width: 52px; transition: width 260ms; }
```

`slider` exposes `::track`, `::fill` and `::thumb`; `progress` and `meter`
expose `::track` and `::fill`; `checkbox` and `radio` expose `::indicator`;
`switch` exposes `::track` and `::thumb`. Core keeps the value, input and
accessibility. See
[control parts](../spec/04-styling.md#62-control-parts-hostpart).

Keyframes are percentage-only:

```css
@keyframes pulse {
  0% { opacity: 0; }
  100% { opacity: 1; }
}
```

`from` and `to` aliases are rejected in this first release, and keyframe stop
values must stay literal rather than using `var(...)`. Theme variables belong
on the animation shorthand itself, for example
`animation: pulse var(--animation-duration-fast) var(--animation-curves-bezier-standard)`.
Each percentage stop may also declare `animation-timing-function`; the
validated timing function is used for interpolation until the next stop.

#### Staggered lists

Sequence a list by giving each row a delay computed from its position:

```lua
local rows = {}
for index, app in ipairs(apps) do
    rows[index] = { id = app.id, name = app.name, delay = math.min(index - 1, 8) * 40 .. "ms" }
end
tiles = rows
```

```xml
{#for tile in tiles key={tile.id}}
  <box class="tile" style:animation-delay={tile.delay}><text>{tile.name}</text></box>
{/for}
```

```css
.tile { animation: rise 200ms ease-out backwards; }
@keyframes rise { 0% { opacity: 0; transform: translate(0px, 8px); } 100% { opacity: 1; } }
```

- **Key the loop.** An item animates when its key first appears. Reordering,
  or an insertion that changes its delay, does not replay it. A key that leaves
  and returns is a new item.
- **Cap the delay**, as `math.min` does here, so a long list is not still
  arriving after a second. A new item in a list that is already open waits for
  its position's delay too; set the delay to `"0ms"` once the list has opened if
  it should appear at once.
- **Use `backwards`**, or an item shows its final style during its delay, then
  jumps to the first stop.
- An item removed from the list disappears at once, running or not.
- Under reduced motion the delay is dropped with the duration.

---

### Programmable materials

Bind `material` to a SkSL fragment body to process a box and its children as
one offscreen layer. Use `source.eval(p)` to read its pixels at position `p`.
Nest material boxes to apply multiple passes. Use `material-time` and
`material-values` for changing uniform inputs without rebuilding the shader.
The computed text color supplies `tint`, so class rules can theme the effect.
See [programmable materials](../spec/04-styling.md#122-programmable-materials)
for the fragment inputs and limits.

Give an element a `render-source` name so another material in the same component
can sample it. Use `render-target` for a source that needs its own viewport and
should appear only inside the material. A child component can make that texture
available to its parent with `render-export`.

```xml
<!-- In Preview.mesh -->
<box render-source="thumbnail" render-target="320 180" render-export="true">
  <text>Playback</text>
</box>

<!-- In the embedding component -->
<Preview render-import="thumbnail=preview" />
<box class="reflection" material={reflection} material-source="preview" />
```

The material scales the texture into its own box. The parent chooses the alias
on each mount, so two instances of `<Preview>` can supply different textures.

To share a dedicated target with a promoted child surface of the same
component instance, use `render-source="shared:thumbnail"` with
`render-export="true"` on the primary surface and
`material-source="shared:thumbnail"` in the child. Live frames stay separate.
Use `material-source={frameHandle}` directly on a surface allowed to view
the frame. A portal capture can only be viewed by the requesting primary
surface.

## Complete example

```xml
<template>
  <row class="nav-shell">
    <box class="meta">
      <text class="meta-label">Current</text>
      <box class="meta-pill">
        <text class="meta-pill-text">{active}</text>
      </box>
      <button
        class="volume-widget"
        onclick={onVolumeClick}
        title={volume_tooltip}
        aria-label="Open audio controls"
      >
        <text class="volume-glyph" aria-hidden="true">{volume_icon_name}</text>
        <box class="volume-copy">
          <text class="volume-label">Volume</text>
          <text class="volume-value">{volume_label}</text>
        </box>
      </button>
    </box>
  </row>
</template>

<script lang="luau">
active = "Dashboard"
volume_icon_name = "audio-volume-muted"
volume_label = "0%"
volume_tooltip = "Volume unavailable"

local audio = require("mesh.audio@>=1.0")

effect(function(self)
    local audio_percent = audio.percent
    if audio.muted or audio_percent == 0 then
        volume_icon_name = "audio-volume-muted"
    elseif audio_percent < 34 then
        volume_icon_name = "audio-volume-low"
    elseif audio_percent < 67 then
        volume_icon_name = "audio-volume-medium"
    else
        volume_icon_name = "audio-volume-high"
    end

    volume_label = string.format("%d%%", audio_percent)
    volume_tooltip = string.format("Volume %d%%", audio_percent)
end)

function onVolumeClick()
  mesh.shell.toggle_surface("@mesh/quick-settings")
end
</script>

<style>
.nav-shell {
    width: 100%;
    height: 100%;
    justify-content: space-between;
    align-items: center;
    padding-inline: var(--spacing-lg);
    background: var(--color-surface);
    color: var(--color-on-surface);
}

.meta {
    align-items: center;
    gap: var(--spacing-xs);
}

.meta-pill {
    padding-block: var(--spacing-xs);
    padding-inline: var(--spacing-sm);
    border-radius: var(--radius-full);
    background: var(--color-tertiary-container);
}

.meta-pill-text {
    color: var(--color-on-tertiary-container);
    font-size: var(--typography-size-sm);
    font-weight: 700;
}

.volume-widget {
    align-items: center;
    gap: var(--spacing-xs);
    padding-block: var(--spacing-xs);
    padding-inline: var(--spacing-sm);
    border-radius: var(--radius-full);
    background: var(--color-surface-container);
}
</style>
```

---

## Quick reference

| Goal                | Syntax                    |
| ------------------ | ------------------------ |
| Static text         | `<text>Hello</text>`      |
| Dynamic text        | `<text>{variable}</text>` |
| Dynamic attribute   | `title={expr}`            |
| Two-way bind        | `bind:value="variable"`   |
| Event handler       | `onclick={handler}`       |
| Pass content        | `<Card><text slot="detail">…</text></Card>` |
| Place content       | `<slot />`, `<slot name="detail" />` |
| Slot filled?        | `{#if slots.detail}`      |
| Selectable text     | `selectable="true"`       |
| Focus order hint    | `tabindex="0"`            |
| Theme token         | `var(--color-surface)`    |
| Translation key     | `{t("key")}`              |
| Tooltip             | `title="..."`             |
| Screen reader label | `aria-label="..."`        |
| Hide from AT        | `aria-hidden="true"`      |

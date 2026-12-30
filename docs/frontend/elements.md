# MESH Native Elements

MESH elements are shell-native retained UI primitives. They are inspired by familiar coverage categories from HTML, Qt Widgets/layouts, and Flutter, but they are not compatibility targets. MESH owns parsing, retained rendering, Luau event delivery, accessibility metadata, diagnostics, styling hooks, and shell interaction rules.

The admission rule for a new element lives in
[Platform Philosophy §4](../spec/00-philosophy.md#4-elements-enforce-shared-standards).
Elements enforce stable interaction, layout, and accessibility standards so
authors do not independently recreate essential behavior. Recurring visual
patterns and desktop features belong in components: a volume control composes
existing elements and a service interface. Settings and devtools are ordinary
components, not new native element families. The taxonomy below describes
existing coverage and does not make visual reuse alone a reason to expand core.

## Native Element Model

Lowercase tags are built-in MESH elements. PascalCase tags are imported components. Native elements have source-level semantics, shared metadata, runtime state, style hooks, Luau event handlers, and accessibility defaults. Later behavior phases add richer rendering and interaction against this contract rather than redefining element names.

## Element Families

| Family | Representative Tags | Purpose |
|--------|---------------------|---------|
| Layout | `box`, `row`, `column`, `grid`, `stack`, `spacer`, `divider`, `scroll-area` | Compose retained shell layouts. |
| Structure | `section`, `header`, `footer`, `group`, `form-row` | Add semantic grouping for styling and accessibility. |
| Display | `text`, `icon`, `image`, `badge`, `progress`, `meter`, `tooltip`, `avatar`, `shortcut` | Present read-only content and status. |
| Action | `button`, `icon-button`, `toggle-button`, `command-button`, `link-button` | Trigger Luau actions. |
| Text and numeric input | `input`, `textarea`, `search`, `password`, `number-input`, `stepper` | Capture text or numeric values. |
| Choice and menu | `select`, `option`, `checkbox`, `switch`, `radio`, `radio-group`, `segmented-control`, `menu`, `menu-item`, `command-item`, `separator`, `preference-row` | Present choices, menus, and command rows. |
| Container | `panel`, `popover`, `dialog`, `sheet`, `tabs`, `tab`, `accordion`, `details` | Own open/closed, grouped, or surface-like UI regions. |
| Collection | `list`, `list-item`, `table`, `cell`, `tree`, `empty-state` | Present repeated or structured shell data. |
| Shell | `slot`, `surface`, `widget` | Connect component composition and shell-owned surfaces. |

## Common Attributes

Common attributes include `id`, `class`, `part`, `style`, `ref`, `label`, `aria-label`, `role`, `aria-role`, `title`, `disabled`, `readonly`, `required`, `value`, `checked`, `selected`, `expanded`, and `invalid`. Element-specific phases may add narrower attributes, but shared attributes keep diagnostics and Luau state handling consistent across families.

Any painted subtree can serve as a named `render-source` for a material. Give
it a `render-target` viewport to keep the subtree out of surface layout and
input. Use `render-export="true"` to let the embedding component import it.
An exported target named `shared:name` is available to child surfaces of
the same component instance. Materials can also sample a live frame handle.
See [programmable materials](mesh-syntax.md#programmable-materials).

### Desktop drag and drop

On Wayland, a module with `shell.drag.send` can offer UTF-8 text with
`drag-text` or local file references with `drag-uris`. Set exactly one.
A module with `shell.drag.receive` can accept a matching payload by setting
`drop-type="text"` or `drop-type="files"` and declaring `ondrop`. For example

```xml
<button drag-text={message} drag-icon={previewIcon} onclick={copyMessage}>Copy message</button>
<box drop-type="files" ondrop={receiveFiles}>
    <text>Drop files here</text>
</box>
```

```lua
previewIcon = "document-send"

function receiveFiles(event)
    for _, uri in event.uris do
        table.insert(references, uri)
    end
end
```

A real primary pointer press followed by six logical pixels of motion
starts a copy drag. The source data and optional `drag-icon` are the values
at press time. The icon accepts an unqualified semantic name, resolved through
the source module's icon chain and tinted with the element's text color.
MESH omits the preview if the name is absent, invalid or unavailable when
the drag starts. It never uses a screenshot or a supplied file path. The drop handler receives `event.text`
for text or `event.uris` for files, plus `event.pointer.x`,
`event.pointer.y` and `event.current.key`. A file source supplies
newline-separated percent-encoded `file:///` URIs. The receiver gets the
original URI strings. Treat all dropped data as untrusted. A reference grants
no access to the file. The transfer limit is 256 KiB and 256 URIs. Empty,
invalid or oversized data is rejected as a whole.

Offer a keyboard-accessible action for the same task. The developer window
has no native drag protocol. See [module permissions](../spec/01-module-system.md#7-capabilities--security).

## Layout And Display Elements

Phase 87 makes the layout, structure, and display subset usable for shell composition. These layout and display elements are the first behavior slice built on the native taxonomy.

Layout primitives:

| Tag | Behavior |
|-----|----------|
| `box` | Generic retained container. |
| `row` | Horizontal flex layout. |
| `column` | Vertical flex layout. |
| `grid` | Conservative source-level grid metadata. `columns` and `rows` accept fixed pixel tracks such as `120px` and `auto`; broader browser grid syntax is diagnosed. |
| `stack` | Overlay composition using existing absolute positioning and z-order behavior. |
| `spacer` | Flexible empty space, typically with flex growth or explicit size. |
| `divider` / `separator` | Visual separator elements. |
| `scroll-area` | Canonical semantic scroll region. Runtime behavior remains compatible with existing `scroll` and `scroll-view` tags. |

Structure primitives:

`section`, `header`, `footer`, `group`, and `form-row` lower to compatible runtime containers while preserving source semantics through metadata, accessibility roles, labels, and style hooks. Use these tags when the grouping matters to styling or assistive technology, not to request browser-like document behavior.

Display primitives:

| Tag | Behavior |
|-----|----------|
| `text` | Text content. `font-features` takes OpenType feature tags separated by spaces or commas: `tag` enables one, `-tag` disables it and `tag=n` selects an alternate (for example `font-features="tnum"` for digits of equal width). |
| `icon` | Icon theme or source-backed icon. |
| `image` | Image source with accessible alternate text. `src` accepts a file path, a service `blob` handle, or a service `frame` handle. A live frame fits the image box while preserving its aspect ratio. A file is rasterized at the box's device size, up to 2048 px a side and 16 MiB; a larger box (a full-output picture on a large output, or one magnified by a `transform`) shows the largest raster of its proportions stretched over it. See [blobs](../modules/backend-events.md#blobs) and [live frames](../modules/backend-events.md#live-frames). |
| `badge` | Compact status text. |
| `progress` | Progress bar with `value`, `min`, `max`, and `indeterminate`; styled through `::track` and `::fill` parts. |
| `shape` | Vector geometry with fills, strokes, outlines, and shape-aware pointer targeting. Supports `sector`, `arc`, `polygon`, `polyline`, SVG `path`, and `bars`. See [Vector paths](#vector-paths). |
| `tooltip` | Tooltip content or ownership metadata tied into the existing title/tooltip lookup path. |
| `avatar` | Image/icon-backed avatar metadata. |
| `shortcut` | Keyboard shortcut label metadata. |

Material sizes `text` to its line boxes by default. Give wrapping labels
a bounded width and leave the height on `auto` so larger type and longer
translations have room. To limit a paragraph to three lines, use
`white-space: normal` with `line-clamp: 3`. Preserve the full text in
`title` when an abbreviated label needs a tooltip.

`meter` draws like `progress` and exposes the same parts; it has no separate behavior yet.

Native scroll regions default to vertical scrolling and clipping in core,
including with an empty theme. Authors declare a bounded viewport and its content;
core handles wheel/touchpad input, momentum, offset clamping, scrollbar input,
clipping and popup coordinate mapping. No scroll handlers or scripts are required.
`scroll` and `scroll-view` use the same behavior. Explicit overflow and layout
styles can select horizontal scrolling or disable an axis. `scroll-fade: 24px`
fades the viewport edges that have content scrolled past them, over any
background ([04 §12.4](../spec/04-styling.md#124-alpha-masks-mask-image-scroll-fade)).

Use `height: fit` with `max-height: 220px` for a list that grows with its
rows until it needs to scroll. The same rule works horizontally with
`width: fit`, `max-width` and `overflow-x: auto`. To reserve a fixed height,
give the scroll area an explicit size.

```xml
<scroll-area class="panel-scroll">
  <grid columns="120px auto" gap="8" label="Download status">
    <text>Package</text>
    <badge>Ready</badge>
    <text>Progress</text>
    <progress value="{download_percent}" min="0" max="100" label="Download progress" />
  </grid>
</scroll-area>
<style>
.panel-scroll { height: 220px; }
</style>
```

### Vector paths

Sectors and arcs are centered in the box with the shorter half-side as the
outer radius. Their `start` and `end` angles run clockwise from the top.
A sector's `inner` is a fraction between 0 and 1. Polygons and polylines take
`points="x,y x,y"` as percentages of the box.

`type="bars"` draws one filled bar per number in `values` (fractions of the
box height, separated by spaces or commas, or a JSON array, so a service array
binds directly: `values={visualizer.bars}`). Bars share the box width equally,
rise from its bottom, sit `gap` apart, round their corners by the top-left
`border-radius`, and never fall below the `min` fraction. A meter or spectrum
drawn this way is one node: a new sample repaints it without restyling or
patching a list of per-bar elements. At most 512 values are read.

`type="path"` takes SVG path data in `d`, including relative commands,
quadratic and cubic Béziers, and elliptical arcs. The four numbers in `view-box`
set the minimum x, minimum y, width, and height. The default `0 0 100 100`
maps to the element's full layout box. Each axis scales independently.
`fill-rule="evenodd"` makes nested contours into holes. The default
`nonzero` uses their winding direction. `path-fill="none"` draws a stroke only.

Filled shapes clip their background color, gradient, or image to the geometry.
The top side's `border-color` and `border-width` style the stroke. CSS `outline`
follows the contour, including focus outlines. The shape's box still controls
layout. Add `tabindex`, `role`, `aria-label`, and `onclick` to make a
shape keyboard-activatable. Invalid or oversized path data yields empty
geometry. Paths accept at most 16 KiB of authored data and 2,048 normalized
segments.

`clip-children="true"` clips descendant pixels and pointer hits to the filled
contours, including holes. An empty or stroke-only shape clips all ordinary
descendants. Viewport-fixed descendants follow the normal viewport rules.
Backdrop blur inside a path mask uses the in-surface filter. The compositor
receives no rectangular blur region for that descendant.

A `text` element can use the same path syntax in `text-path` and `view-box`.
The first shaped line follows the first contour, with glyph clusters rotated
along its tangent. Text that extends beyond the contour is clipped by whole
clusters. Ordinary text layout still determines the box. Set the width and
height for labels drawn in a fixed coordinate system. The text keeps its
accessibility label. Path text currently has no selection geometry.

## Action And Text Input Controls

Use `button` for actions. Set its state and intent through attributes and put
the visible content in child elements.

```xml
<button class="toolbar-action" onclick={toggle_audio} pressed="{audio_open}" keybind="audio.toggle">
  <icon name="audio-volume-high" />
  <text>Audio</text>
</button>
```

Do not put icon shortcut attributes on `button`. `icon`, `name`, and `src` belong on a dedicated child `icon` or `image` element. The compatibility tags `icon-button`, `toggle-button`, `command-button`, and `link-button` are still accepted, but they lower to the same runtime `button` path and should not be treated as separate native behavior.

Button attributes include `variant`, `pressed`, `disabled`, `busy`, `default`, `destructive`, `keybind`, `command`, and `href`. `command` and `href` are intent metadata; Luau handlers still own the actual command or navigation behavior.

Use the native activation handlers instead of duplicating Enter and Space
in `onkeydown`. A focused button fires `onclick` on press. Choices fire
`onchange` on release, and command rows fire `onactivate` on release.
Roving to another tab also activates it. A submenu uses its parent row's
activation keys and consumes the matching release, preserving focus on
the first enabled child. The user's [keyboard settings](../spec/10-keyboard.md)
control which keys activate each group.

Text and numeric controls use one native runtime input path. Source tags configure semantics:

| Tag | Runtime behavior |
|-----|------------------|
| `input` | Generic single-line input. |
| `textarea` | Input with multiline source metadata. Full multiline editing remains conservative. |
| `search` | Input with search type metadata. |
| `password` | Input with masked source metadata. |
| `number-input` | Input with numeric `min`, `max`, `step`, and `value` diagnostics. |
| `stepper` | Numeric input with stepper source semantics and default step metadata. |

Text inputs support `value`, `placeholder`, `disabled`, `readonly`, `required`, `invalid`, `oninput`, and `onchange`, plus `listbox`, `must-match`, `autoselect` and `onselect` when used as an [editable combobox](#editable-combobox). Runtime edits dispatch `oninput` for immediate value updates and keep `onchange` compatibility for committed/current value handlers. When the script stores the typed text in the state `value` is bound to and later changes that state, the new value replaces the typed text, even if both happen before the next paint. Text the script does not store stays in the field.
Masked inputs interpret selection and caret offsets in source UTF-8 bytes, then
map valid character boundaries to displayed mask positions; invalid offsets
are ignored. An input is masked by `type="password"` or by `masked`: either
paints the mask, keeps the text from the input method and refuses to copy it.
A value wider than its field is clipped to the content box, and a focused field
scrolls it just far enough to keep the caret in view. Caret movement, pointer
placement and the clipboard keys are in
[10 §1](../spec/10-keyboard.md#1-focus-traversal--activation).


```xml
<search value="{query}" placeholder="Search modules" oninput={on_query_input} />
<number-input value="{limit}" min="1" max="20" step="1" onchange={on_limit_change} />
```

Numeric slider bindings treat an unchanged numeric value as a no-op even when
its spelling differs, such as `0` and `0.0`. Text-input bindings retain their
text comparison semantics. A slider's `onchange` runs as its value changes;
`onrelease` runs when a pointer drag ends and after each keyboard step, so it
can commit changes without writing on every pointer movement. After release,
a slider with an `onrelease` handler returns to its bound value even when
a write was rejected and the provider kept its original value. A continuous
`onchange` slider keeps the local edit until the binding changes, so a
keyboard step can continue from the last drag while a reply is in flight.
A literal value initializes a slider that keeps the user's edit. The fill and
thumb glide to a value a press, key or binding sets and follow a drag exactly
([control parts](../spec/04-styling.md#62-control-parts-hostpart)).
Use `slider:focus-visible` or `slider:focus-visible::thumb` for the keyboard
outline. A mouse drag keeps the slider focused without showing that outline.
`scroll` containers take `::track`/`::thumb` and `input` takes
`::placeholder`/`::selection`/`::caret` as style-only parts the painter reads.

## Choice Controls And Menus

Phase 89 adds native behavior for the choice/menu controls that need distinct value or focus semantics: `select`, `checkbox`, `switch`, `radio-group`/`radio`, and `menu`. `segmented-control`, `menu-item`, `command-item`, `separator`, and `preference-row` remain configured source elements over existing runtime primitives until they need separate rendering or value behavior.

Use static child `option` elements for selects:

```xml
<select value="{language}" onchange={on_language_change} aria-label="Language">
  <option value="en">English</option>
  <option value="sk">Slovak</option>
</select>
```

Selecting an option dispatches `onchange` on the parent `select` with the option `value`. `option` supports `value`, `selected`, and `disabled`.

`checkbox` and `switch` dispatch `onchange` with a boolean checked value. `radio` dispatches its string `value`, and nested radios are exclusive within their parent `radio-group`.

Menus use roving focus for command rows. Use child `icon`, `text`, and `shortcut` elements for menu content; menu items activate through `onclick` or `onactivate`.

```xml
<menu aria-label="Audio menu">
  <menu-item onactivate={toggle_mute} keybind="audio.toggle">
    <icon name="audio-volume-muted" />
    <text>Mute</text>
    <shortcut>Ctrl+M</shortcut>
  </menu-item>
</menu>
```

## Containers And Collections

Phase 90 adds native source semantics for the container and collection elements needed by shipped shell surfaces.

Containers include `popover`, `dialog`, `sheet`, `tabs`, `tab`, `accordion`, and
`details`. Dialogs and sheets own a modal focus scope by default. Opening moves
focus inside; Tab/Shift+Tab wrap there; closing restores the opener. Set
`modal="false"` for ordinary traversal, or use `focus-scope="true"` on another
container to opt into focus entry/return (`modal="true"` also traps focus).

Bind `open={visible}` to a script variable. Escape and outside primary presses
write false and emit `openchange` with `{ open, reason }`; expression bindings
use an `onopenchange` handler to accept the proposal. Outside modal presses are
consumed, including release, so background controls cannot activate. A dialog
or sheet without `open` remains visible as a structural container. Explicit
`open=false` hides dialogs, sheets, menus, `details` and `accordion` from
layout, paint, focus order and semantics.
Backdrop appearance remains authored styling.

Menus support `Home`/`End`, enabled-row Up/Down navigation across grouping
wrappers, and text typeahead against accessible labels or child text. Prefixes
expire after 700 ms; repeating a character cycles matches. Nest a
`<menu open={submenu_open}>` inside a menu item: Right (Left in RTL), Enter or
Space opens and enters it; Left (Right in RTL) or Escape closes that level and
returns to the parent item. The same `openchange` binding contract applies.
A nested menu with `open-on="hover"` opens as the pointer enters its item. Moving diagonally toward the open submenu briefly delays switching to a sibling. This works for submenus placed on either side. Reversing direction selects the sibling immediately.

In a managed popover, place a search input immediately before the menu in
Tab order. Down enters the results and Up from the first row returns to the
input. Use a wrapping row of equal-sized menu items for grid navigation with
all four arrows. In a managed popup with `grab="click"`, Tab and Shift+Tab
wrap within the popup until dismissal. Other managed popups resume host
traversal at the ends.

Inline `<popover>` nodes, including roots of local `require("./panel.mesh")` components, are promoted to compositor popups when open, which lets a short parent surface such as a panel host content that paints outside its own buffer. Open or closed, they take no space in the parent's flow and never paint there; a closed popover maps nothing. Only a popover that is a surface module's own template root is the surface itself. Author placement with `anchor-ref`, `anchor`, `gravity`, `offset-x`, `offset-y`, and `constrain`; avoid manifest surface geometry for embeddable popovers.

When the popup resizes, gravity holds the anchored edge steady throughout
the transition. A popup opening upwards grows and shrinks above the trigger.
Its controls can still receive keyboard focus and `click()` when the parent
slot has zero size and clips its contents. A closed popup adds nothing to
the parent's scroll range.

Use logical pixels for popup dimensions and offsets, including on scaled
outputs. The first frame uses the parent's scale, then the compositor sets
the popup's own scale. When the compositor flips or slides the popup,
assistive technology receives the new positions of the controls inside it.

When a panel or dock can move, bind all four popup properties together.
In a revision 5 module with `@mesh/overlay-kit` in `mesh.uses.modules`,
the placement helper keeps the gap on the opening axis.

```luau
local placement = require("@mesh/overlay-kit/placement")
popup = computed(function()
    return placement.popup(surface.edge, 8, "end", "bottom")
end)
```

```mesh
<popover anchor-ref="trigger" anchor={popup.anchor} gravity={popup.gravity}
         offset-x={popup.x} offset-y={popup.y} open={open}>…</popover>
```

The gap is in logical pixels. Omit alignment to center, use `start` or
`end` for aligned corners, or `grow-start` or `grow-end` to grow from the
center of the trigger. The last argument gives the opening direction for
a floating surface. For components with a `side` prop,
`placement.side(surface.edge, side, "bottom")` resolves `auto` and
`auto-end` and preserves explicit choices. See
[placement context](../spec/04-styling.md) for the corresponding CSS keys.

When a promoted popover closes, its subtree receives `mesh-surface-exiting` and
the popup stays mapped while that exit animates: at most its longest `opacity`
(or `all`) transition, and no longer than something in the subtree is still
transitioning or a keyframe animation runs.

Popovers and surfaces open out of the element that opened them and close back
into it [by default](../spec/04-styling.md#opening-from-the-trigger). Do not
write a scale or slide for that. A panel with a motion of its own sets
`open-origin: none` on its `<popover>` or surface root; without an exit rule it
then unmaps on the next frame, even when it inherits transitions from the
theme.

Anchors, offsets and screen-edge constraints use the popup's laid-out content
box. Shadow/filter reserves paint outside that geometry, so large shadows do
not add an invisible gap between the popup and its trigger or the screen edge.

Write a popover's `transform-origin` for the placement you ask for, such as
`50% 0%` below a trigger. When the compositor flips or slides the popup to keep
it on screen, the gap you wrote as `offset-x` or `offset-y` is kept on the new
side and the origin [stays at the trigger](../spec/04-styling.md#transform-origin-of-a-moved-popup).

### Popover disclosure

`open-on` hands a popover's open/close policy to core, so a trigger and a
popover in different components need no forwarded events:

```xml
<!-- trigger component -->
<button ref="themeButton" aria-haspopup="true" title={t('nav.select_theme')}>…</button>
<ThemeSelector />

<!-- ThemeSelector -->
<popover open={open} anchor-ref="themeButton" open-on="hover" onopenchange={onOpenChange}>…</popover>
```

| `open-on` | Opens | Closes |
| --- | --- | --- |
| `manual` (default) | script writes `open` | script writes `open` |
| `hover` | pointer enters the trigger | 400 ms after the pointer leaves trigger and popup; re-entering either cancels |
| `click` | press on the trigger | press on the trigger again |
| `combobox` | typing or an arrow key in the anchored text field | a commit; see [Editable combobox](#editable-combobox) |

Both managed modes also:

- hold the popover open while a press that started inside it (a slider drag)
  is captured, and resume hover intent on release;
- open on ArrowDown from the trigger and toggle on the button activation keys
  (Enter and Space by default) when the trigger has no `onclick` of its own,
  then move focus into the popup.
- close on Escape while focus is on the trigger or inside the popup, returning
  focus to the trigger;
- close on a press outside trigger and popup, including a press on another
  MESH surface, and when Tab moves focus out of both while the pointer is not
  over them;
- close when the compositor dismisses the popup (for example, when a grab ends),
  so the next trigger press opens it again.

A press is matched against the trigger at the press position, even when no
pointer motion came before it.

The controller never keeps its own copy of `open`. It writes a bare
`open={variable}` binding in the owning component, then dispatches
`openchange` with `{ open, reason }`, where `reason` is one of `hover`, `leave`,
`trigger`, `keyboard`, `escape`, `outside`, `focus`, `dismiss`, `input` or `commit`
(the last two from a combobox). Any other `open`
expression is left alone, so `onopenchange` is then the only channel. Scripts
may still write `open` directly; the controller picks the change up on the next
frame.

While any popover anchored to it is open, a trigger matches `:expanded`, its
accessible `expanded` state is true, and its tooltip is suppressed. Triggers do
not maintain `aria-expanded` or `data-tooltip-disabled` themselves.

Use `grab="hover"` or omit `grab` for hover-open menus. Hover popovers do not take a compositor grab because an `xdg_popup` grab requires a recent click serial; `open-on="hover"` handles dismissal while the pointer crosses from trigger to popup. Use `grab="click"` only for click-open popovers that should use compositor outside-click dismissal and keyboard focus ownership. On Hyprland the grab is a `hyprland_focus_grab_v1` whitelisting the popup and its parent rather than an `xdg_popup` grab: Hyprland does not return pointer focus to the parent after a grabbed popup closes, so the next click on the trigger would be lost. A press outside both surfaces dismisses the popup; presses on the parent reach it, and the core closes the popover as for any outside press.

On compositors using `xdg_popup` grabs, open the popup directly in the
button or key handler. Right-clicks, middle-clicks and physical key presses
can authorize a grab. Each press authorizes one popup from the same
component. Scripts opening a popup from a timer or automation without a
recent physical press still display it, but cannot obtain that grab.

Popover promotion depends on the compositor protocols MESH already targets: `wlr-layer-shell-v1` plus `xdg_popup` support via layer-shell `get_popup`. This is expected on wlroots-family compositors, KDE, and Hyprland. GNOME does not expose layer-shell as a stable target, so GNOME support remains outside the current shell compatibility boundary rather than a separate popover fallback requirement.

### Editable combobox

A text field that filters and picks from a list is a combobox. Point the field
at a list box and core supplies the keyboard, input-method, focus and semantic
behaviour ([10 §1.1](../spec/10-keyboard.md#11-editable-combobox)); the script
only filters and reacts to the choice.

```xml
<search ref="city" listbox="cityResults" must-match="true" autoselect="true"
    value={query} oninput={onQuery} onselect={onCity} aria-label={t("city.search")} />
<popover open={open} anchor-ref="city" open-on="combobox" anchor="bottom-left" gravity="bottom-right"
    aria-label={t("city.results")}>
  <scroll class="city-scroll">
    <list ref="cityResults" role="listbox" busy={loading} aria-label={t("city.results")}>
      {#for city in results key={city.id} window=30}
        <list-item class="city-row" value={city.id} label={city.name} disabled={city.closed}>
          <text>{city.name}</text>
          <text class="city-country" aria-hidden="true">{city.country}</text>
        </list-item>
      {/for}
      <empty-state hidden={loading or #results > 0}>{t("city.none")}</empty-state>
    </list>
  </scroll>
</popover>
```

```luau
function onQuery(text)      -- committed text only; never preedit
    query = text
    loading = true
    search(text)            -- results may arrive later and replace the list
end

function onCity(event)      -- { value, label, text, reason }
    if event.value then choose(event.value) end
end
```

```css
list-item { border-radius: 8px; }
.city-row:hover { background: var(--color-surface-container-high); }
.city-row:focus-visible { outline: 2px solid var(--color-primary); }
```

| Attribute | On | Meaning |
| --- | --- | --- |
| `listbox` | any text field | `ref` (or `id`) of the list box; makes the field a combobox |
| `must-match` | the field | Only an option can be committed; Enter commits no free text, and uncommitted text reverts on Escape or when the field is left. Default: free text |
| `autoselect` | the field | The first enabled option is active whenever none is (type, then Enter picks the top result) |
| `role="listbox"` | the list | Marks the list box; its `list-item`s become options, counted and positioned |
| `value` | each option | Stable identity: the active option follows it when results change. Defaults to the option's accessible name |
| `label` | each option | Text written into the field on commit. Defaults to the option's accessible name |
| `busy` | the list box | Results are loading: `autoselect` waits and Enter does not commit a result it picked earlier |
| `open-on="combobox"` | a popover anchored to the field | The popup opens on typing and arrows and closes on commit, Escape, outside press and focus leaving |

The active option matches `:focus-visible` but not `:focus`, so give rows one
focus style and it serves both Tab focus and the combobox. Put the base
`list-item {}` rule before class rules: MESH has no specificity. An option may
keep its own `onactivate`/`onclick`; it runs for a click and for Enter alike,
before `onselect`.

Without a popover the list box is always shown, which suits a launcher or
command palette whose field and results share one panel (`@mesh/phosphor-rail`'s
launcher). `event.reason` is `enter`, `tab` or `click`. A free-text field also
calls `onselect` with `value = nil` when Enter commits its text. Set
`selected` on the option that is the current value; it is independent of the
active option.

### Shared context menu and dialog

`@mesh/overlay-kit` exports the context menu and the dialog the shipped shells
share. A module that uses them gets the active theme's menu and dialog look
and the keyboard behaviour below without styling a popover of its own. List the
kit in `uses.modules`, import the two components and keep each instance with
`bind:this`:

```xml
<button ref="mixes" onclick={openIt} onauxdown={onPress} onkeydown={onKey} aria-haspopup="true">Mixes</button>
<ContextMenu bind:this={menu} label={t("actions")} items={items} onpick={onPick} onrefocus={onRefocus} />
<OverlayDialog bind:this={confirm_remove} name="removeDialog" tone="danger"
    title={t("remove.title")} message={t("remove.message")} confirm_label={t("remove.confirm")}
    onconfirm={onRemove} onrefocus={onRefocus} />
```

```luau
local ContextMenu = require("@mesh/overlay-kit/menu")
local OverlayDialog = require("@mesh/overlay-kit/dialog")

function onPress(event)
    if event.pointer.button ~= 0x111 then return end
    local bounds = event.current_target.bounds
    menu.show("mixes", event.pointer.x - bounds.left, event.pointer.y - bounds.top)
end

function onKey(event)
    if event.key == "ContextMenu" or (event.key == "F10" and event.modifiers.shift) then menu.show("mixes") end
end

function onRefocus(name) refs[name]:focus() end
```

The kit cannot focus an element of its host, so `onrefocus(ref)` asks the host to
take focus back once an overlay closes.

Bind the dialog under a name other than `Dialog`: tag names are matched without
case, and `dialog` is the built-in element.

| Component | Inputs | Calls |
| --- | --- | --- |
| `menu` | `label` (accessible name), `items`, `onpick(id)`, `onclose(reason)`, `onrefocus(ref)`, `name`; prop `width` | `show(ref, x?, y?)` opens at the element named `ref`: at offset `x`, `y` from its top-left corner, or below it when they are omitted. `close()` |
| `dialog` | `title`, `message`, `confirm_label`, `cancel_label`, `tone` (`"danger"` for a destructive action), `field_label` and `field_placeholder` for one text field, `error`, `busy`, `onconfirm(value)`, `oncancel(reason)`, `onrefocus(ref)`, `name`; props `width`, `side`; markup between the tags lands above the buttons | `show(ref, value?)` opens beside the element named `ref` with the field holding `value`. `close(keep_focus?)` |

A menu item is `{ id, label, hint?, icon?, danger?, disabled? }` or
`{ separator = true }`; `hint` is the shortcut text shown at the row's end.
`onconfirm` leaves the dialog open, so a refused action can set `error` and let
the user correct the field; call `close()` when it succeeded. Enter in the field
confirms.

A closed menu or dialog ignores presses that land while it animates out, so
`onpick` and `onconfirm` do not run after it was dismissed. Moving focus into
a dialog closes a click-opened popover it was opened from, along with the
button that would anchor it: close that popover and open the dialog from the
popover's own trigger instead, as Nocturne's night panel does.

Both are click-opened popovers whose trigger is the element passed to `show`,
for as long as they are open and no longer. The core disclosure controller
therefore closes them on Escape, on a press outside and when the compositor
dismisses the popup, and wraps Tab inside them, while a primary press on that
element keeps its own meaning when they are closed. Focus moves into the popup
when it opens: to the first enabled row of a menu, to a dialog's field, else to
its confirm button, or to Cancel when `tone` is `"danger"`. Escape, a chosen
row, Cancel and `close()` return focus to the element passed to `show`; a press
outside leaves focus where it landed. A handler that opens another overlay or
moves focus itself says so, or the returning focus would take it back: `onpick`
returns `true`, and a dialog is closed with `close(true)`. Arrow keys, `Home`,
`End` and typeahead move between menu rows as in any `menu`.

Ref names resolve across a surface, so give each instance after the first on one
surface its own `name`; the kit derives the refs of its rows, field and buttons
from it. Their look comes from the kit's `--overlay-*` tokens
([04 §4.1](../spec/04-styling.md#41-token-families)), and their entrance
animation is dropped under reduced motion. The kit's own root is a sample of
both, for theme authors.

### Progressive disclosure

Keep advanced settings out of the way with a button and a `<details>` body. The
button is the control; `details` is only the collapsible region, has no
built-in summary row and toggles nothing itself:

```xml
<button aria-expanded={advanced} aria-controls="advanced" onclick={toggle_advanced}>
  Advanced
</button>
<details id="advanced" open={advanced} aria-label="Advanced settings">
  <switch checked={verbose} onchange={set_verbose} aria-label="Verbose log" />
  <button aria-expanded={more} aria-controls="more" onclick={toggle_more}>More</button>
  <details id="more" open={more} aria-label="More settings">…</details>
</details>
```

- While `open` is false the body takes no space and its controls are in neither
  Tab order nor the accessibility tree. Without `open` it is always shown.
- Opening leaves focus on the button; Tab goes into the body.
- When the body collapses around the focus, focus moves to the control whose
  `aria-controls` names it, else to the Tab stop before it. Collapsing never
  moves focus that is elsewhere.
- `Escape` does not collapse it. Content that should close on Escape or an
  outside press is a [popover](#popover-disclosure).
- Levels nest. Collapsing an outer level leaves the inner `open` as it was, so
  reopening shows what the user had open.

A collapsed body is still built, and child components in it run from the start.
Put expensive content in `{#if advanced}…{/if}` inside the `details`: its
components start when the body first opens, and collapsing drops their nodes. It
does not stop them. A component that has started keeps its state, effects and
service subscriptions until its surface unloads, so reopening shows it as it
was. Only an item leaving a keyed `{#for}` unmounts its component
([03 §1](../spec/03-components.md#1-the-mesh-file)).

### Light dismiss

Content that expands in place inside a surface, such as a panel growing out of
a bar, is not a popup, so nothing closes it when the user turns elsewhere. Any
element can ask for that with `light-dismiss`:

```xml
<box light-dismiss={expanded} ondismiss={close}>…</box>
```

While `light-dismiss` is true, an interaction outside the element fires its
`dismiss` event. The element does not change by itself; the handler decides.
`event.reason` is:

| `reason` | The user |
| --- | --- |
| `outside` | pressed the primary button outside the element: elsewhere in the surface, on another MESH surface, or on a window or the desktop |
| `focus` | moved keyboard focus to another client, on a compositor that does not report outside presses |

A press in a popover declared inside the element counts as inside. A press on a
MESH surface also does its usual work there.

Presses outside MESH depend on the compositor, and the surface needs
`keyboard_mode` `on_demand` or `exclusive`:

- With `hyprland_focus_grab_v1` (Hyprland), the shell holds a focus grab while
  an element waits. The grab gives the surface the keyboard, and the press that
  ends it goes to no window, as with a `grab="click"` popover.
- Elsewhere the signal is the keyboard leaving the surface, reported as
  `focus`. A surface that never had the keyboard gets no signal, and with
  focus-follows-mouse, moving the pointer onto a window is enough.

Set `light-dismiss` only while there is something to dismiss: a value that is
always true holds the grab all the time. A handler that leaves it true after a
press outside MESH is not asked about later ones until the value has been
false.

Do not set `light-dismiss` for content that opened on hover: it would take the
keyboard from the window the user is typing in. Set it once the user uses the
content, which `onpresswithin` on the element reports for a press on anything
inside it.

Tabs are an activatable group:

```xml
<tabs label="Debug views">
  <tab selected="{view == 'overview'}" onactivate={show_overview}>Overview</tab>
  <tab selected="{view == 'surfaces'}" onactivate={show_surfaces}>Surfaces</tab>
</tabs>
```

`tabs` has the `tab-list` role and `tab` the `tab` role. Set
`aria-orientation="vertical"` on a vertical list (default horizontal); each
visible tab is numbered "n of m" automatically
([09 §1](../spec/09-accessibility.md)).

The group is a single Tab stop. Arrow keys, `Home` and `End` move between its
tabs and activate the one they land on; a pointer press activates too, so
`onactivate` is the only handler a tab needs. Style the shown tab with
`:selected` ([10 §1](../spec/10-keyboard.md#1-focus-traversal--activation)).

Collections start with `list` and `list-item`. List items can expose `selected`, `active`, `disabled`, `onclick`, and `onactivate`. `table`, `cell`, `tree`, and `empty-state` carry semantic metadata and style hooks, but rich table/tree keyboard models are deferred.

```xml
<list label="Surfaces">
  <list-item selected="{is_current}" onactivate={open_surface}>
    <text>{surface_id}</text>
  </list-item>
  <empty-state hidden="{has_rows}">No recent surface activity</empty-state>
</list>
```

## Shared State

Shared state names are `disabled`, `read-only`, `required`, `focused`, `selected`, `checked`, `expanded`, `pressed`, `invalid`, `active`, and `value`. Not every element uses every state. Element metadata defines which states apply, and the runtime exposes applicable state through retained nodes, style hooks, accessibility metadata, and Luau event payloads.

## Events

Elements use Luau handler attributes such as `onclick`, `oninput`, `onchange`, `onselect`, `onactivate`, and `onopenchange`. Handlers are normalized to event names such as `click`, `input`, `change`, `select`, `activate`, and `openchange`. Controls that own a value should use shared value/change plumbing rather than bespoke per-control state workarounds.

## Style Hooks

Style hooks are based on stable element tags, classes, ids, and state pseudo-classes. Common pseudo-state hooks include `:disabled`, `:readonly`, `:required`, `:focus`, `:focus-visible`, `:selected`, `:checked`, `:expanded`, `:pressed`, `:invalid`, and `:active`.

## Accessibility

Native elements carry accessibility roles, focusability, labels, descriptions, value metadata, checked/selected/expanded state, and keyboard shortcut metadata where applicable. Interactive controls should have an accessible name through visible text, `label`, or `aria-label`.

## Diagnostics

Unsupported attributes, unsupported event handlers, invalid values, invalid nesting, missing assets, and missing accessible names should produce actionable diagnostics. Diagnostics should identify the tag, the attribute or event, why it is unsupported, and what the author can do instead.

For Phase 87, diagnostics intentionally keep the layout/display scope narrow: unsupported complex grid syntax is rejected, progress range/value fields must be numeric, boolean progress fields must be boolean-like, structure elements reject control value state, and tooltip ownership must point at a non-empty owner id.

For Phase 88, diagnostics reject button icon shortcut attributes, unsupported browser form/navigation behavior, invalid numeric input values, non-positive numeric steps, and invalid boolean state values.

For Phase 89, diagnostics validate choice/menu state attributes, require non-empty `option` and `radio` values when authored statically, and reject invalid boolean state values.

For Phase 90, diagnostics validate container and collection boolean state attributes and require non-empty labels on interactive popover/dialog containers when authored statically.

## Deferred Element Behavior

The following families remain defined by the native element taxonomy but are not expanded yet: rich data-driven option APIs, authored modal backdrops, rich table/tree behavior, full gallery proof, distinct `meter` runtime behavior, distinct action button runtimes, and full multiline text editing.

## Relationship To HTML Qt And Flutter

MESH is MESH-native, not HTML-compatible, Qt-compatible, or Flutter-compatible. HTML, Qt Widgets/layouts, and Flutter provide coverage references so the element library is broad enough for shell surfaces. MESH does not implement browser form submission, native platform widget embedding, Flutter widget semantics, or one-for-one toolkit behavior.

## Shipped Surface Proof

The v1.16 element library is proven on shipped shell surfaces rather than a separate gallery. Navigation uses native action and choice controls. Audio popover uses popover semantics, slider, buttons, and icon content. Debug inspector uses dialog, tabs, tab, list, list-item, and empty-state semantics. The text-selection proof surface covers selectable text and clipboard behavior.

These proofs intentionally keep behavior shell-native. Browser form submission, full modal backdrop/trap behavior, rich table/tree models, and data-driven select APIs remain explicit future work.

# 09 — Accessibility

> Part of the [MESH Specification](README.md).

Accessibility is a **by-design property of the element model**, not an
opt-in layer. Every rendered node carries semantic metadata; the same
semantic tree serves keyboard navigation ([10](10-keyboard.md)), assistive
technology (via AccessKit, §3) and machine consumers — automation and
LLMs ([11](11-automation-ipc.md)). One tree, three audiences. A running shell
publishes it on the AT-SPI bus (§3), so a screen reader such as Orca reads MESH
surfaces.

## 1. The semantic tree

**Status: shipped** (roles, names, states and relationships for shipped
element families), publishing the tree to assistive technology (§3) and
exporting it over the automation IPC ([11 §3.1](11-automation-ipc.md#31-semantic-tree)).

Each `WidgetNode` contributes a semantic node with:

| Field | Source |
| ----- | ------ |
| **role** | Element kind (`button`, `slider`, `checkbox`, `menu`, `menuitem`, …) or explicit override (including `heading`) |
| **level** | `aria-level` (`1..=6`) for `heading` nodes, published as AccessKit `level` (invalid or out-of-range values are ignored) |
| **name** | `aria-labelledby`, else visible text → `label` → `aria-label` → `alt` (first available), so an `aria-label` does not replace visible text. A control with none of these falls back to its `title`, then its `placeholder`. A **container** (region, group, list, list box, menu, toolbar, dialog, tab list, tab panel, radio group, landmark, grid) is named by its author only: its text belongs to the nodes inside it. A popover without a name takes its trigger's |
| **description** | `aria-description` → `title` → `tooltip` (first available, unless it is already the name), followed by `aria-describedby` text |
| **value** | Control value metadata (slider value/min/max, input text, progress) |
| **state** | checked / selected / expanded / disabled / focused / pressed |
| **focus metadata** | focusable, tab position, keyboard shortcut metadata from resolved keybinds |
| **set size / position** | `aria-setsize` / `aria-posinset` (positive integers); a windowed `{#for}` list sets both on every built item so the unbuilt items still count |
| **tab sets** | `tabs` is role `tab-list` (AccessKit `TabList`) and `tab` is role `tab`. A tab list publishes `aria-orientation` (`horizontal` or `vertical`; horizontal when absent or invalid), exposed as the AccessKit orientation, so a vertical list such as the Settings sidebar announces up/down arrows. Each visible tab, at any depth under its list and outside nested tab lists, gets `position_in_set` and `set_size` automatically; an authored `aria-posinset` / `aria-setsize` wins and hidden tabs are not counted |
| **combobox** | A text field with `listbox="ref"` is role `combobox` and `controls` that list box, including one presented in a promoted popup. It is `expanded` while the list box is shown. A node with `role="listbox"` is role `listbox`; its visible `list-item`/`option` descendants, at any depth and outside nested lists, are role `option` with `position_in_set` and `set_size` (authored values win, so a windowed list still counts unbuilt options), `selected` and `disabled`. While the field is focused its `active_descendant` names the active option, as does the list box's; the option is never `focused` ([10 §1.1](10-keyboard.md#11-editable-combobox)) |
| **relationships** | parent/child order, tooltip ownership, popover trigger ↔ surface, `controls`, `active_descendant` |

Core elements come with correct default semantics — a `button` is focusable
with role `button` without author work. Authors add meaning, not plumbing.

## 2. Authoring contract

```xml
<button
  title="Open audio controls"          <!-- tooltip + AT description -->
  aria-label="Open audio controls"     <!-- AT name when there is no visible text -->
  aria-pressed="{isMuted}"             <!-- state, reactive -->
  onclick={onVolumeClick}
>
  <icon name="audio-volume-high" aria-hidden="true"/>
  <text class="volume-value">{volume_label}</text>
</button>
```

Rules:

- Interactive controls must have an accessible name: visible text, `label`,
  or `aria-label`. Use `aria-label` to name a control that shows no text, and
  `title` for tooltip text, which is also its description.
- `aria-hidden="true"` removes decorative nodes (icon glyphs duplicating a
  label) from the semantic tree.
- A windowed `{#for}` list (`docs/frontend/mesh-syntax.md`) builds only
  the items near its viewport, so each built item carries `aria-setsize` (the
  full item count) and `aria-posinset` (its one-based ordinal), and the
  list's spacer boxes are `aria-hidden`.
- Headings use `role="heading"` (or `aria-role="heading"`) with `aria-level`
  in `1..=6` (e.g. `<text role="heading" aria-level="2">Display</text>`),
  mapping to AccessKit `Role::Heading` and `level`. Out-of-range or
  non-integer levels are dropped.
- State attributes (`aria-pressed`, `checked`, `selected`, `expanded`) bind
  reactively like any attribute.
- A `<popover>` trigger (its `anchor-ref` target) exposes `expanded=true`
  when any anchored popover is open and `expanded=false` when all are closed.
  This overrides authored `aria-expanded` and includes popovers hidden from
  the semantic tree, such as those promoted to a child surface.
- All author-facing text is localizable ([07](07-i18n.md)) — accessible
  names go through the same catalogs as visible strings.
- Surface roots declare `mesh.accessibility: { role, label }` in the
  manifest; enabled frontends omitting it get
  `missing_frontend_accessibility` graph diagnostics. The role describes the
  surface, a container such as `toolbar`, `group` or `dialog`; a widget whose
  root holds a button is a `group`, not a `button`.
- Focus must show: keep the platform outline, or replace it with a
  `:focus-visible` style that is as easy to see.

## 3. AccessKit integration

**Status: shipped** on the Wayland backend, through AccessKit and its AT-SPI
adapter.

**What is published.** Each shown top-level surface is one window of the
`mesh-shell` application on the accessibility bus, named by its root's
accessible name (the manifest's `mesh.accessibility.label`), else its module
id. Below it sit the surface's semantic nodes with their role, name,
description, value, range and step, states (disabled, checked, pressed,
selected, expanded, busy, invalid, required, read-only), set size and
position, orientation, heading level, keyboard shortcut and relationships.
`alert` and `status` nodes are live regions. A text input also publishes its
text as a text run, which is what AT-SPI's text interface reads; while it is
focused, its caret and selection go with it, in characters. A masked input
publishes neither. An unnamed region, group of boxes or image is published as
a generic container, so decoration is not announced.

| Case | Behavior |
| ---- | -------- |
| Promoted popover or window | Published inside its owner's window, under the node that holds it. Focus inside it is the owner's focus. Popover bounds follow the content position the compositor configures, including flips and slides, excluding the shadow reserve |
| Scroll viewport | Content bounds include all ancestor scroll offsets on the same surface. Scrolling moves the content and leaves the viewport's own bounds in place. A promoted popup starts a new coordinate space. |
| Tooltip | Not a node: its text is its trigger's description |
| Hidden surface | Has no window; showing it publishes it again |
| Several outputs | Each per-output instance of a root is its own window |
| Locked session | Only lock-screen surfaces are published or accept actions |
| `auth-prompt` surface | Published like any window, but accepts only focus: every session process can reach the bus, so a request there must not answer for the user |
| Masked input (`type="password"`, `masked`) | Role `password`; its value and text are never published |
| Focus | The focused node of the surface; the window itself when none is focused or the focused node was removed. The window whose surface (or one of its popups) holds the keyboard is the active one |

**Actions.** A request from assistive technology runs the element action a
script's `refs.<name>` call or the keyboard would run, on the shell thread, so
the element's handlers and the capability checks on what they request apply
unchanged. Only a published node can be acted on, and only with an action it
was published with. Press (and expand or collapse) is offered by a node that
has its own `onclick` or `onactivate`, by every native checkbox, switch,
radio and option, and by the trigger of an `open-on="click"` or `"hover"`
popover; another node offers no press, and AT-SPI gives it no action
interface. A disabled control offers no action.

| Request | Effect |
| ------- | ------ |
| press | The element's click or activation handlers; a checkbox or switch toggles, a radio or option is picked, and `onchange` runs, as with the keyboard |
| focus / blur | Moves the surface's focus; it cannot give the surface the keyboard |
| expand / collapse | Opens or closes the trigger's popover, also when the trigger's own `onclick` does something else; elsewhere the same as press |
| set value | A slider takes the clamped number and runs `onchange` then `onrelease`; an editable input takes the text and runs `oninput` then `onchange` |
| increment / decrement | One slider step |
| set selection | Moves an input's caret and selects from the anchor to it |
| replace selection | Types the text over an editable input's selection, or at its caret, and runs `oninput` then `onchange` |
| scroll into view | As `refs.<name>:scroll_into_view()`, including targets in an open popup's own scroll containers |

AT-SPI itself offers a screen reader press, focus, scroll into view, caret and
selection placement, and a numeric set value; the others are reachable through AccessKit only.

**Cost.** Publication starts when the desktop's accessibility switch
(`org.a11y.Status.IsEnabled`, which a starting screen reader sets) turns on.
Before that the shell holds one idle thread watching that switch, opens no
window and converts no tree, and it drops every window when the switch turns
off. While it is on, an in-place update converts changed nodes and the
descendants of any viewport whose scroll offset changed. A structural frame converts the surface's tree and
still sends only the nodes that differ. A promoted popover has no dirty record
of its own, so its subtree is converted on every frame of its owner while it
is open. All D-Bus work happens on the adapter's thread. A missing session
bus, a missing accessibility bus or a bus that goes away stops publication
until the shell restarts, and affects nothing else. `MESH_ACCESSIBILITY=0`
turns it off.

**Desktop controls (shipped).** Settings → Accessibility reads the session's
AT-SPI status through the optional `mesh.accessibility` service.
`@mesh/atspi-accessibility` subscribes to `org.a11y.Bus` while a consumer is
present. Its `set_enabled` command writes only `org.a11y.Status.IsEnabled` and
confirms the result by reading it back. The switch is unavailable without
the service. It cannot turn support off while the desktop requests a screen
reader through `ScreenReaderEnabled`. That preference does not establish
whether a reader is running. A separate Launch action starts Orca through
`mesh.apps` when its desktop entry is available. Neither action changes
autostart entries. [Sticky shortcut keys](10-keyboard.md#4-settings-shapes)
work independently of AT-SPI.

**Limits.** A Wayland client cannot learn where its surface is on screen, so
bounds are relative to the surface in logical pixels, and AT-SPI's screen
coordinates equal its window coordinates: pointer review by screen position
does not work. Bounds inside a promoted popup are placed at its trigger's
anchor rectangle, not where the compositor put the popup. A layer surface that
never takes the keyboard is never the active window, so a screen reader reaches
it through its object tree rather than by focus.

## 4. Keyboard access

Keyboard behavior is part of the accessibility contract and specified in
[10 — Keyboard](10-keyboard.md): everything clickable is keyboard-reachable
and activatable; focus is visible (themeable `:focus` styles); menus support
roving arrow navigation, Tab transfer, Escape, and return focus; resolved
keybinds surface as shortcut metadata on subscribed controls.

## 5. Reduced motion and contrast

**Status: shipped.**

- Themes provide modes for contrast needs (high-contrast is a mode like
  dark/light — [04 §1](04-styling.md)). A theme has one only if it declares it.
- The shell setting `shell.motion.reduced` holds the user's reduced-motion
  preference; when set, the animation engine finishes non-essential transitions
  at once, runs no keyframe animations, and layout changes land without
  animating ([04 §10](04-styling.md)). Components can match
  `@context (motion: reduced)` ([04 §6.1](04-styling.md#context-rules-context))
  but normally shouldn't need to — the engine handles it.
- `mesh.settings.set_reduced_motion(enabled, scope?)` writes that setting to the
  shared document or, with `scope = "profile"`, to the active profile; `null`
  removes the layer's entry. The Reduce motion switch in `@mesh/settings` uses
  it.
- `--focus-ring-width` ([04](04-styling.md), `2px` by default) is the thickness
  of the platform focus outline. A theme or the user may raise it.
- Settings → Accessibility gathers text size, shell scale, cursor size, high
  contrast, reduced motion, reduced transparency, a thicker focus ring and how
  key hints are shown.

## 6. Diagnostics

Accessibility gaps are authoring diagnostics, same machinery as everything
else ([01 §9](01-module-system.md)).

**Shipped:** a frontend without `mesh.accessibility` gets the graph diagnostic
`missing_frontend_accessibility`.

**Shipped:** the element-level checks. They run in two places and share their
rule names. Neither runs in a frame of a running shell, so they cost nothing
while MESH is idle or animating.

*In the source.* Each `.mesh` file is checked for what its text alone proves. A
dynamic value, a child component or a slot may supply what looks missing, so
those are left to the second check. The language server shows the findings as
warnings (`mesh.accessibility.<rule>`), and the graph's authoring diagnostics
(`accessibility_<rule>`, `mesh-shell config doctor`) list them per module.

*In the running tree.* `mesh-shell doctor --accessibility [profile...]
[--json]` boots each profile in a private headless shell, shows every root,
opens every popover through its trigger, checks the composed, styled and
laid-out trees, and tabs once through each. It also prints the source findings.
It exits with 1 when it reports an error; hints alone pass. A component test
runs the same check with `ui:accessibility_issues()`
([component tests](../testing/component-tests.md)).

| Rule | Reports | Source | Tree |
| ---- | ------- | :----: | :--: |
| `missing_name` | An interactive control without an accessible name | ✓ | ✓ |
| `unlabelled_dialog` | A dialog or sheet, or a popover without a named trigger, that has no name | ✓ | ✓ |
| `invalid_role` | A role outside the vocabulary; it would be announced as a plain container | ✓ | ✓ |
| `invalid_state_value` | An `aria-*` or `tabindex` value outside its vocabulary or range | ✓ | ✓ |
| `role_without_owner` | A tab, menu item, option, radio, list item, row or tree item outside its container role | | ✓ |
| `nested_control` | A control inside a button, link, menu item, option, switch, checkbox or radio | | ✓ |
| `click_without_keyboard`, `not_keyboard_reachable` | Something clickable that Tab and the arrow keys do not reach | ✓ | ✓ |
| `click_without_role` | A clickable element whose role does not say so | ✓ | ✓ |
| `focusable_in_hidden` | A focus stop inside `aria-hidden` content | ✓ | ✓ |
| `hidden_focus` | An element that looks the same with and without the keyboard focus (text inputs show their caret and are exempt) | ✓ | ✓ |
| `keyboard_trap` | An element Tab does not leave | | ✓ |
| `low_contrast` | Text below WCAG AA (4.5:1; 3:1 from 24 px, or 18.5 px bold). Text over a translucent surface is reported only when it fails over both black and white; text over an image is not judged | | ✓ |
| `small_target` (hint) | A target under 24×24 px with another one within 12 px of its centre | | ✓ |

Every finding names the tag, the attribute, the reason and the fix. An element
whose click only repeats what another control or key does, such as a scrim that
closes on a press, declares it with `role="presentation"`, or with
`tabindex="-1"` on a button that assistive technology should still offer.

Shipped themes are held to WCAG AA by the theme crate's `control_contrast`
tests: each text role on its surface at 4.5:1, input outlines and the focus
ring at 3:1.

Finalized component memo entries retain semantic projections and child text.
After runtime annotation, unchanged subtrees keep their normalized metadata;
changed child text updates ancestor names, and inherited visibility or disabled
state invalidates affected descendants. Rebuilds still validate the complete
tree's identity invariants before publishing semantics.

## 7. One tree, machine consumers

**Status: shipped.**

The same semantic tree — not a parallel structure — is what the automation
IPC snapshots and the MCP server exposes to LLMs
([11](11-automation-ipc.md), [12](12-mcp.md)). This is a deliberate
incentive: making a module accessible *is* making it automatable and
AI-legible. A module with good roles, names, and states needs zero extra
work to be scriptable; a module with `aria-hidden` soup is broken for every
consumer at once and the diagnostics say so.

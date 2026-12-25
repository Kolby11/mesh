# 09 — Accessibility

> Part of the [MESH Specification](README.md).

Accessibility is a **by-design property of the element model**, not an
opt-in layer. Every rendered node carries semantic metadata; the same
semantic tree serves keyboard navigation ([10](10-keyboard.md)), assistive
technology (via AccessKit, §3) and machine consumers — automation and
LLMs ([11](11-automation-ipc.md)). One tree, three audiences. Nothing publishes
the tree outside the shell process yet, so screen readers cannot see a MESH
surface.

## 1. The semantic tree

**Status: shipped** (roles, names, states and relationships for shipped
element families); publishing the tree to assistive technology (§3) and
exporting it over IPC are **target**.

Each `WidgetNode` contributes a semantic node with:

| Field | Source |
| ----- | ------ |
| **role** | Element kind (`button`, `slider`, `checkbox`, `menu`, `menuitem`, …) or explicit override (including `heading`) |
| **level** | `aria-level` (`1..=6`) for `heading` nodes, published as AccessKit `level` (invalid or out-of-range values are ignored) |
| **name** | `aria-labelledby`, else visible text → `label` → `aria-label` → `alt` (first available), so an `aria-label` does not replace visible text |
| **description** | `aria-description` → `title` → `tooltip` (first available), followed by `aria-describedby` text |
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
  `missing_frontend_accessibility` graph diagnostics.

## 3. AccessKit integration

**Status: target.** `mesh-core-render` can convert a semantic tree
into an AccessKit `TreeUpdate`, but only behind the `renderer-accesskit`
feature, which no shipped build enables. Nothing calls the conversion outside
that feature's own checks and there is no platform (AT-SPI) adapter, so no
accessibility tree reaches the desktop.

When it lands, roles, names, values, states, set size and position, and
keyboard shortcut metadata flow into the platform accessibility tree per
surface, including promoted child surfaces (popovers). Focus and semantics
cross the surface boundary with the component tree, so a popover reads as part
of its logical parent. Until then, "mapped to AccessKit" elsewhere in this
chapter describes that conversion.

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
  **Not yet connected:** the Reduce motion switch in `@mesh/settings` zeroes the
  theme's animation duration tokens instead of writing this setting, so
  reduced motion proper is set by editing the settings document.

## 6. Diagnostics

Accessibility gaps are authoring diagnostics, same machinery as everything
else ([01 §9](01-module-system.md)).

**Shipped:** a frontend without `mesh.accessibility` gets the graph diagnostic
`missing_frontend_accessibility`.

**Target:** the element-level checks. Nothing reports these yet, and invalid
state or level values are ignored silently:

- missing accessible name on an interactive control;
- invalid nesting / role misuse for the covered families;
- invalid state attribute values;
- interactive popover/dialog containers without labels.

These diagnostics identify the tag, attribute, reason, and the concrete fix.

Finalized component memo entries retain semantic projections and child text.
After runtime annotation, unchanged subtrees keep their normalized metadata;
changed child text updates ancestor names, and inherited visibility or disabled
state invalidates affected descendants. Rebuilds still validate the complete
tree's identity invariants before publishing semantics.

## 7. One tree, machine consumers

**Status: target**, with the IPC and MCP server it describes.

The same semantic tree — not a parallel structure — is what the automation
IPC snapshots and the MCP server exposes to LLMs
([11](11-automation-ipc.md), [12](12-mcp.md)). This is a deliberate
incentive: making a module accessible *is* making it automatable and
AI-legible. A module with good roles, names, and states needs zero extra
work to be scriptable; a module with `aria-hidden` soup is broken for every
consumer at once and the diagnostics say so.

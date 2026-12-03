# 04 — Styling & Theming

> Part of the [MESH Specification](README.md).

A theme is a **module with metadata plus CSS**. Scalar design values (color,
typography, spacing, radius, elevation, animation, icon style) are CSS custom
properties in `theme.css`; default styles for primitives are semantic CSS
rules. The runtime compiles that CSS into the token and component-default
model the renderer uses.

## 1. Model

1. **CSS variables are the tokens.** Themes author `--color-primary`;
   components reference `var(--color-primary)`. Token groups are prefixes
   (`color`, `spacing`, `typography`, `radius`, `elevation`, `animation`,
   `shadow`, `icon`, `font`). The versioned semantic contract below fixes public
   names and meanings; themes choose their values. Components extend it with
   their own declared tokens and shared token families (§4), each defaulting
   through contract roles, and local CSS custom properties remain available.
   Unknown-token reads return `nil` and static reads outside the contract warn.
   **Compatibility is by construction:** every token a component may read
   resolves through the contract, so any installed component works under any
   installed theme. A theme can only make a component look more or less
   tuned, never broken.
2. **One theme active at a time** (winner-takes-all — mixed token sets
   produce incoherent UI). Modes (dark / light / high-contrast) live *inside*
   a theme and are user-switchable at runtime. This is the deliberate
   opposite of icon/font/language packs, which are ordered multi-active
   chains. **Shipped:** `@mesh/material` is one theme with `dark` and
   `light` modes. Quick settings switches the active theme's mode through
   `mesh.theme.set_mode`, choosing the mode whose `color_scheme` matches. A
   theme without such a mode leaves the control disabled rather than
   switching themes.
3. **Themes are modules** (`mesh.kind: "theme"`), hot-swappable, with no
   privileged default.
4. **`node` is the inheritance root.** Every element starts from
   the core defaults for its native element, inherits the theme's `node` rule, then its
   tag rule (`button`), then module-scoped defaults, then local styles.
5. **Module theme contributions are scoped.** A UI module's tokens/defaults
   apply only inside its own rendered subtree; a token family's tokens apply
   inside the subtrees of the modules that use it.
6. **The theme follows the user.** The active theme is a shared user choice
   that survives switching shells. A composition may recommend a theme; a
   profile may pin one ([08 §1.1](08-settings.md#11-profile-scope)).

## 2. Theme pack shape

**Status: shipped** (CSS theme loading, modes, tokens); manifest fields per
[01 §3](01-module-system.md).

```json
{
  "name": "@alice/theme",
  "version": "0.1.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "theme",
    "contributes": {
      "themes": [{
        "id": "alice", "label": "Alice", "tokenContract": "1.0", "default_mode": "dark",
        "modes": { "dark": "themes/dark/theme.css", "light": "themes/light/theme.css" }
      }]
    }
  }
}
```

```css
/* theme.css — tokens in :root, defaults in semantic rules */
:root {
  --color-primary: #7A5AF8;
  --color-surface: #121217;
  --spacing-md: 8;
  --radius-md: 8;
  --animation-duration-fast: 90;
  --animation-curves-bezier-standard: cubic-bezier(0.2, 0.0, 0, 1.0);
}

node   { color: var(--color-on-surface);
         transition: color var(--animation-duration-fast) var(--animation-curves-bezier-standard); }
button { background: var(--color-primary); border-radius: var(--radius-md); }
button:hover { background: var(--color-primary-container); }
```

Theme CSS supports a restricted selector surface: `:root`, `node`, semantic
element selectors, and supported pseudo-states. Native control parts (`slider::thumb`) are
semantic too (§6.2). Module-specific selectors
belong in module scopes (§4), not global theme rules. Components compose transitions from duration and curve tokens. Legacy
`animation.default.*` shell recipes are retired and are outside the semantic
contract.

### 2.1 Semantic token contract

**Status: shipped, version 1.1.** The authoritative machine-readable vocabulary
is [semantic-tokens-v1.json](../../crates/core/foundation/theme/src/semantic-tokens-v1.json),
owned by the platform and independent of any theme stylesheet. It lists CSS
names, intended value kinds and whether the theme or resource composition
supplies them. Script names use the existing canonical dotted form, for example
`--color-on-surface` / `color.on-surface` and
`--animation-duration-short` / `animation.duration.short`.

The vocabulary covers semantic color roles (including selection), typography,
spacing, shape/radius, borders, elevation/shadows, motion/state opacity, backdrop
effects, icon sizes/axes and font roles. Theme modes provide every entry marked
`theme`; font roles and gated variable-font axes are resource-backed entries.
Base16 palette variables and retired shell recipes are outside the public
vocabulary. A theme may declare local palette variables and use them internally.

Each theme contribution declares the contract version it was written
against, e.g. `tokenContract: "1.1"`. Removing or changing a role's meaning
requires a new major contract. A minor version only adds roles, and every role
added after 1.0 carries a platform `default` written in older roles (1.1 adds
`--color-focus-ring` = `var(--color-primary)`, `--animation-lift-hover` and
`--animation-lift-press` = `0px`). A theme declaring any minor version of the
current major is therefore complete: roles it omits take their defaults,
resolved against that theme's own values, with `ContractDefault` provenance.
Only roles without a default are required of the declared version.

Doctor warns for missing/unknown version declarations, incomplete declared
contracts and unknown token reads. These authoring warnings leave modules
loadable. Missing tokens retain normal runtime resolution behavior.

LSP `var()` completions include this contract, locally declared CSS variables,
the owning module's declared tokens, and its directly imported token families.
Module and family names use their normalized CSS spelling; unrelated modules'
tokens stay out of completion. LSP and `config doctor` share CSS-token and
Luau-AST analysis for static `var()` and
`mesh.theme.token()` / imported theme-proxy reads, including template expressions
and CSS-capable prop defaults. Comments, quoted CSS content and unrelated Lua
strings do not count as reads. Dynamic names remain runtime lookups. Local CSS
custom properties, module-declared scoped tokens and explicitly namespaced
private references such as `@alice/widget.color.accent` are accepted without
claiming a new public semantic role.

### 2.2 Recommended fonts and icons

**Status: shipped.** A theme contribution may name the resources it is designed
around, most preferred first:

```json
"recommends": {
  "fonts": ["SF Pro Display", "Inter", "Google Sans Flex", "Noto Sans"],
  "icons": ["WhiteSur-dark", "Papirus-Dark"],
  "composition": "@mesh/glass"
}
```

`composition` names the composition module the theme is designed for. It is
advisory: selecting a theme never switches profile. `mesh.theme.themes[]
.recommends.composition` publishes it, and Settings offers to switch to the
profile of the same short name and shows the glass-strength controls only when
the active theme recommends `@mesh/glass`. The shipped `material` theme
recommends `@mesh/desk` and turns every `--glass-backdrop-*` token off.

Selecting the theme writes the first installed font family to
`shell.fonts.ui_family` and the first available icon theme or icon pack to
`shell.icons.default_pack`, in the same settings transaction as the theme and
where an explicit font or icon pick would be written (the active profile, or
the shared settings without one). A list with no installed entry leaves that
setting unchanged. Picking a font or icon theme afterwards overrides the
recommendation until the next theme selection; changing only the mode adopts
nothing. Entries are exact fontconfig family names and XDG icon-theme or pack
ids. `mesh.theme.themes[].recommends` publishes each theme's lists.

## 3. The load-time cascade

**Status: target** (this replaces the old write-on-install model — Mesh no
longer writes module contributions into the user's theme file; any code doing
so is deleted).

The **effective theme is composed in memory at load** from these layers,
later winning:

```
1. active theme pack root tokens (per active mode) + contract defaults for omitted roles
2. module and token-family mesh.theme declarations (module-scoped defaults)
3. the pack's @module blocks (the theme tuning a module or family)
4. user token overrides  (from the settings store, 08)
```

**Shipped:** the order above, contract defaults, and token-family sharing. A
module's own declaration of a name shadows the same name from a family.

- No compiled cache artifact; recomposition happens on theme/mode switch,
  module (un)install, and settings change, then `ThemeChanged` fires and
  surfaces re-resolve `var(--…)` on the next frame. No module code runs
  during a swap.
- Uninstalling a module simply drops its layer; remaining references to its
  tokens become unresolved-token warnings.
- The base shell defaults pack is the template and recovery point: creating a
  theme = copy base, edit `theme.css`, select in settings.

Per-node resolution order (shipped):

```
ComputedStyle::default()
→ base shell defaults → active theme node → active theme tag rule
→ module-scope node → module-scope tag rule
→ local stylesheet rules → pseudo-state rules → inline styles → user part rules
```

## 4. Module theme contributions (`mesh.theme`)

**Status: shipped shape; storage moves to the load-time cascade (§3).**

UI modules may declare module-owned tokens and subtree-scoped component
defaults:

```json
"theme": {
  "tokens": { "weather.color.sunny": "#F6B73C" },
  "defaults": {
    "components": {
      "base":         { "transition": "background-color var(--animation-duration-fast) var(--animation-curves-bezier-standard)" },
      "button":       { "border-radius": "var(--radius-md)" },
      "weather-chip": { "background": "var(--weather-color-sunny)" }
    }
  }
}
```

- `base` maps to the module-scoped `node` rule; tag keys override core
  primitives inside that module's subtree only; custom keys are module-local
  component defaults.
- Invalid token names, invalid properties, or unresolved `var(--…)`
  references are install/load diagnostics.
- Contributions are not theme-variant-specific in v1.
- Module tokens are referenced with their prefixed name
  (`var(--weather-color-sunny)`); root tokens stay unqualified. A dotted
  manifest name and its CSS property name the same token
  (`glass.rim.hover` ≡ `--glass-rim-hover`).
- References inside a module token resolve in its module scope before checking
  root tokens. An explicitly qualified dotted name uses the longest installed
  module ID that prefixes it.
- **Shipped:** a module token's namespace may not be a contract group
  (`color.rim` is rejected), so it can never shadow a contract role.
- **Shipped:** each declared token's default must resolve through contract
  roles or other tokens the module can see; doctor reports
  `token_default_outside_contract` otherwise. Declared tokens are the
  module's public styling hooks.

### 4.1 Token families

**Status: shipped.** A `library` module may declare `mesh.theme.tokens` and
nothing else theme-related. Every enabled module listing it in
`mesh.uses.modules` sees those tokens in its subtree, so several components
share one vocabulary that is not part of the core contract (for example
`@mesh/glass-material`'s `--glass-rim`). Doctor and the LSP accept reads of
family tokens in the modules that use the family. A family that becomes
widely shared is a candidate for a future contract minor version.

The shipped `@mesh/glass-material` family exposes
`--glass-backdrop-{pill,card,dock,panel,flare,lens}` as whole `backdrop-filter`
values. Glass components consume those hooks for blur, refraction and dispersion;
the active theme can tune each tier in its family block. Liquid Glass and both
Frutiger Aero modes provide overrides.

Settings uses separate material tokens for its window, toolbar, sidebar,
grouped cards, dividers, switches and stepper buttons. The Settings, launcher,
notification and quick-settings surfaces share the family's window, card,
control and border tokens. Nocturne, Paper, Tapedeck, Bubblegum and Liquid
Glass provide their own values. Tapedeck uses sharp corners, paired outer
shadows and a raised control gradient for the bevel. Bubblegum uses wider
outlines and offset shadows. Settings requests the design’s 1280 × 880
window size and wraps paired cards into one column at narrow sizes. Tapedeck
uses a compact title bar.

Liquid Glass uses a dark translucent panel with a lighter card tint. Reduce
transparency replaces the Settings panel gradient with the opaque color
supplied by `--glass-settings-solid` and masks the glass tier backdrop
filters. Turning it off restores the current glass strength.

The wallpaper module exposes `--wallpaper-base`, `--wallpaper-glow-primary`
and `--wallpaper-glow-secondary`. The three gradients paint when the shell has
no configured backdrop image. The backdrop image takes precedence when set.

### 4.2 Theme tuning and component internals

**Status: shipped.** A theme tunes a module or family with an `@module` block:

```css
@module "@mesh/glass-material" {
  :root { --glass-rim: #ffdcff40; }   /* declared token: stable hook */
  button { border-radius: 8px; }      /* element rule: stable */
  .pill { opacity: 0.9; }             /* class/id: the module's internals */
}
```

Declared tokens and element-type rules (with states) are the stable styling
surface. Class and id selectors reach into markup the module may rename in any
release; doctor reports `theme_styles_component_internals` for each. A value
set for a token the installed target does not declare reports
`theme_sets_undeclared_module_token`. A block for a module that is not
installed is harmless. Declared style parts (§4.4) provide a stable public
way to restyle exposed component elements.

### 4.3 Independent modules

**Status: shipped.** `mesh.theme.independent: true` declares that a module
deliberately ignores the active theme (a brand mark, an art piece). Coverage
reports list it so users learn of it before they discover it.

### 4.4 Public style parts and user stylesheets

**Status: shipped.** Native elements expose static, space-separated names with
`part="glyph volume-glyph"`. Names start with an ASCII letter or underscore and
continue with ASCII letters, digits, underscores or hyphens. Bindings, empty
names and `part` on a component instance are rejected. A part belongs to the
module authoring that element, including its local components; importing a
component does not transfer its parts to the host module. Parts are a versioned
public styling API: renaming or removing one is a compatibility change.

The user stylesheet lives in `settings.shell.theme.stylesheet` in a profile's
JSON document. Shared `shell.theme.stylesheet` can supply a fallback; a profile
string replaces it, and an empty string disables it for that profile. A stylesheet
alone does not pin the theme, and releasing a theme pin preserves the stylesheet.

```json
{
  "settings": {
    "shell": {
      "theme": {
        "stylesheet": "@mesh/navigation-bar::part(frame) { border-radius: 12px; }"
      }
    }
  }
}
```

Each rule targets one scoped module and one exposed part:
`@mesh/navigation-bar::part(glyph) { opacity: 0.8; }`. Optional pseudo-states may
follow `::part()`: `:hover`, `:focus`, `:focus-visible`, `:active`, `:disabled`,
`:checked` and the window states in §6.1; multiple states require all to match.
Class/id selectors, private element targets, combinators, imports, container
queries and keyframes are rejected in user CSS. Ordinary supported declarations,
`var()` references and custom properties retain the normal style semantics.
Rules apply in source order **after component and inline declarations**. Custom
properties are resolved before ordinary properties across the full cascade.
A part name never matches another module or an unmarked element.

Profile activation, theme selection and settings reload prepare the stylesheet
with the candidate theme. Invalid CSS retains the last-known-good live settings
and theme; removing the string's contents clears its effects. The stylesheet
limit is 256 KiB. Interaction dependencies include user rules, including layout
invalidation for geometry or custom-property changes.

LSP completes exposed module parts inside the stylesheet string in settings and
profile documents. LSP and `mesh-shell config doctor` warn when a referenced part
is missing or its module is uninstalled; those rules remain stored so restoring
or reinstalling the module restores the customization. The navigation bar
exposes `frame`, `start`, `center`, `end`, `volume-button`, `glyph` and
`volume-glyph`.

## 5. User customization

Through the settings store ([08](08-settings.md)), generated UI, and CLI:

```json
"shell": {
  "theme": {
    "active": "@alice/theme",
    "mode": "dark",
    "tokens": { "color-primary": "#FF6B00" }
  }
}
```

`tokens` is the sparse user override layer of the cascade (§3). An override of a
token family entry (`@mesh/glass-material.glass.backdrop.panel`) reaches every
module that uses the family. `mesh.theme.set_tokens({ name: value | null })`
patches this layer where the active theme selection lives (`null` removes an
entry; at most 64 entries per call) and recomposes the theme in the same
transaction. The optional `"accessibility"` layer argument patches the separate
`shell.theme.accessibility_tokens` map. That map supplies effective values above
the ordinary overrides and follows the active theme selection's scope. A pinned
profile uses its own accessibility token map. An accessibility token map authored
directly in a profile counts as a local theme override. Per-component overrides
stay in component styles (`.my-widget { --color-primary:
var(--color-tertiary); }`) and cascade like CSS variables; the registry-level
token read still returns the theme value.

## 6. Consuming tokens

**Shipped:** themes and components share one restricted CSS lowering with
absolute source spans, reference classification and keyframe stop representation.
Component prop handling and validated animation easing are runtime projections.
Successful lowerings share immutable storage in a per-thread LRU capped at 16
sources and 8 MiB of retained source/AST payload. Inputs are limited to 2 MiB
and 64 nested delimiters. Source text and source offset both participate in
cache identity; failures never replace a valid cached lowering. Theme recipes
retain authored spelling while component declarations use canonical CSS.

**Shipped:** token aliases resolve within an immutable theme revision and retain
scalar types. Unchanged snapshot clones share alias resolutions; mutation
invalidates them. The style resolver shares parsed color and numeric token
projections across frames in bounded revision caches. Node custom properties
and component props still take precedence. Indexed static color, numeric, edge, corner and dimension declarations carry
typed assignment operations; inherited text values preserve parent inheritance.
Other property-specific token lowering remains a target.

- **In `<style>`**: `var(--…)` — the only styling path components should use
  for design values.
- **From script**: the `mesh.theme` interface —
  `token(name)`, `tokens(group)`, `modes()`, `active_mode()`,
  `set_mode(name)`; events `ThemeChanged(theme_id, mode)`,
  `TokenChanged(name, value)`.
- **Props**: a `token`-typed prop exposes a controlled, theme-aware knob
  ([03 §3.2](03-components.md)).
- Icon style (axes, sizes) and font roles are theme tokens too
  (`--icon-*`, `--font-*`) — see [05 §7](05-icons.md), [06 §3](06-fonts.md).

### Bounded service snapshots and details

**Shipped:** `mesh.theme` publishes an inline snapshot capped at 24 KiB of
serialized JSON, leaving room inside the 64 KiB command envelope. Small states
keep their existing fields. Large states omit `tokens` and `provenance` first;
if necessary, catalogs and other fields also move out of line. An omitted field
means “read details”, not an empty collection. Ordinary host token reads and
rendering continue to use the complete committed theme.

Every snapshot includes `details: { revision, bytes, chunk_bytes, encoding }`.
The detail revision fingerprints the entire full document, including catalog,
resource and durable-setting facts; it is distinct from the rendered theme's
`revision`. With `theme.read`, call
`read_details({ revision: state.details.revision, offset: 0, limit: 4096 })`.
Responses contain `data` (a JSON text fragment), `next_offset` (a UTF-8 byte
offset or null), `total_bytes` and `revision`. Concatenate fragments, then parse
JSON to recover the complete original state, including every token value and
provenance entry. Limits clamp to 4–4096 source bytes; escaping still leaves
each response below 25 KiB. Invalid byte boundaries return `invalid_offset`.
A changed document returns `stale_revision` and the current descriptor; restart
from offset zero. No truncated token is presented as a complete value.

The shell reuses immutable serialized detail documents after checking their
complete source values, including catalog, resource and settings facts. It
retains at most the current snapshot and latest change, each capped at 8 MiB
of serialized source; larger documents remain readable without retention.
Profile recovery revalidates these sources before serving cached fragments.

`ThemeChanged` retains its full delta, including removals and provenance-only
changes. Oversized events set `details_required: true` and include a descriptor;
`read_details` with that descriptor retrieves the complete change document.
The latest change document remains available until the next theme change;
older descriptors return `stale_revision`, after which consumers resynchronize
from the current snapshot. `changed_token_count` reports the complete delta
size even when its inline `changed_tokens` array is omitted. `TokenChanged`
still emits once for each changed token when observed; oversized values use
the same change descriptor. If identity fields themselves exceed the inline
budget, the event carries only its descriptor and `details_required`. Consumers
must handle externalized fields in both snapshots and events.

## 6.1 Selector support & cascade order

**Shipped:** compound selectors retain their tag/class/id candidate filter when
pseudo-states change. Pseudo-state dependencies are indexed separately for
invalidation, including all states in multi-state compounds. Class dependencies
include every class atom, independently of the forward candidate bucket.
Targeted updates test changed dependencies for selector entry and exit; nodes
whose matched rules do not change retain their computed style. Inherited text
and custom-property changes still propagate to descendants. Fixed-shape keyed-list
patches, including hover-handler writes, target the changed binding nodes through
retained paths; unrelated items do not add style-resolution work. Runtime style
diagnostics reuse the resolved set even across intervening animation frames.

**Shipped stylesheet boundary:** component `<style>` rules share the owning
surface's cascade. Rules collected from the root, local components, imported
component modules and extension-point contributions can match any node in that
surface's component tree. A `.mesh` file does not introduce an automatic selector
scope. Promoting part of the same tree to a popup keeps that cascade.

Use component- or module-prefixed class names on the target elements, such as
`.glass-status-battery`, to keep internal rules distinct. A generic `.pill` in
one component can restyle a sibling's `.pill`; `.pill.battery` offers no
specificity protection against a later matching rule. Component boundaries and
import order should not be used to contain a selector. Shared visual overrides
should use the declared theme hooks (§4) or props. Module theme defaults retain
their declared module scope; the shared boundary here describes authored
`<style>` selectors.

**Shipped:** component memo entries retain pre-animation styles. Reuse checks
the theme, rule-index revision, component props, container dimensions, inherited
values and annotated node inputs before skipping a clean subtree. Lifecycle
classes and runtime value overrides remain separate from authored memo inputs.

Component `<style>` blocks support a deliberate selector subset: tag, `.class`,
`#id`, `*`, pseudo-states (`:hover`, `:focus`, `:focus-visible`, `:active`,
`:disabled`, `:checked`, the window states below, …), and compounds of those
(`button.primary:hover`).
A native control's parts are addressed as `host::part` (§6.2).
Descendant/child combinators (`.parent .child`, `a > b`) and relational
pseudo-classes (`:has()`) are **not** supported and are rejected at compile
time with a diagnostic — scope styles with classes on the target elements
instead.

### Window-state pseudo-classes

**Status: shipped.** A `role: "window"` surface ([01 §Surfaces](01-module-system.md))
is *told* its size by the compositor, so the same component may be a 920x700
floating window one moment and a fullscreen one the next. The compositor's
`xdg_toplevel` states are projected onto the surface tree as pseudo-states,
alongside `:windowed` for the role itself:

| Selector | True when |
| --- | --- |
| `:windowed` | The surface is realized as an `xdg_toplevel` rather than shell chrome. |
| `:fullscreen` | The window covers a whole output. |
| `:maximized` | The window fills its work area. |
| `:activated` | The compositor considers the window focused. |
| `:tiled` | Any edge abuts a neighbour or a screen edge. |

These are **ambient**: they describe the surface, and because this selector
subset has no descendant combinators, every node in the tree carries them. So
`.sidebar:fullscreen` works directly — a nested element does not need its root
to pass the state down. A layer surface that was never promoted, and every
popup, matches none of them.

`:windowed` differs in kind from the other four: it is MESH's own decision, not
the compositor's, and it is the one that is true of a merely *floating* window.
The four below it are only ever true when it is. It is what a **promotable**
surface ([01 §Promotable surfaces](01-module-system.md)) restyles against to
draw its own chrome for the role it is currently in:

```css
/* One header, two controls; the role decides which is present. */
.dock-back-button { display: none; }
.pop-out-button:windowed { display: none; }
.dock-back-button:windowed { display: flex; }
```

`display: none` takes the hidden control out of layout entirely, so it is not
clickable either — preferable to hiding it visually and leaving a live target.

Driving this from CSS rather than from script state is deliberate: the role can
change from outside the component (a settings override, a compositor keybind
over the automation IPC), and a component that tracked the role in a Lua
variable would disagree with reality the moment it did.

The idiom is to declare the floating size on the base rule and let the filling
states override it:

```css
.window { width: 920px; height: 700px; min-width: 920px; min-height: 700px; }
.window:fullscreen,
.window:maximized { width: 100%; height: 100%; min-width: 0; min-height: 0; }
```

`min-width`/`max-width`/`min-height`/`max-height` take the same values as
`width`/`height` — lengths, percentages, `auto`, and `fit-content` — plus
`none`, which (like `auto`) clears the constraint. A fixed size can therefore
be capped against whatever surface it lands in with `max-width: 100%` instead
of restating the clamp in every filling state.

The `fit` size includes descendant layout extents, including absolute children.
Overflow-clipping viewports stop those extents on each clipped axis: offscreen
scroll content does not enlarge a fit-sized ancestor or its popup surface.
Fixed and promoted surface subtrees do not contribute to ancestor fit sizing.

There is **no CSS specificity**. Matching rules apply in source order and the
last declaration wins, regardless of selector shape (`#id` does not beat
`.class`). Theme component defaults apply before all component rules, and
`@container` queries only gate whether a rule matches — they do not reorder
it.

Root container queries use the content size. While an axis is unmeasured,
queries retain its last definite size. Before that first definite size, the
shell seeds queries from the surface's logical output size, or the common
logical size of all advertised outputs when placement is still unknown.
Unavailable or differing output geometries provide no initial hint. The hint
does not size content or constrain the compositor's buffers; a configured or
measured content axis takes precedence.

## 6.2 Control parts (`host::part`)

**Status: shipped for `slider`, `progress`, `meter`, `checkbox`, `radio` and
`switch`; target for scrollbars and inputs.** A native control
keeps its behaviour in core — value range, pointer and keyboard input, focus
and accessibility — while everything it draws is CSS on named parts. Themes and
components restyle a control with ordinary rules, transitions, keyframes and
`backdrop-filter`; the renderer paints no control-specific appearance.

```css
slider::track { height: 6px; border-radius: 3px; }
slider::fill  { background-color: var(--color-primary); }
slider::thumb { width: 38px; height: 24px; border-radius: 12px;
                background-color: #fbfcfe;
                transition: width 260ms, height 260ms, background-color 200ms; }
slider:active::thumb { width: 52px; height: 32px; background-color: #ffffff1a;
                       backdrop-filter: refract(6px 5px); }
.volume::fill { background-color: var(--glass-indicator); }
```

- The host half is the ordinary single-node subset, so states belong to the
  host (`slider:active::thumb`, `slider:disabled::fill`). The pseudo-element
  ends the selector. An unknown part name, or a part its tagged host does not
  expose, is a compile-time diagnostic.
- Part rules apply in the same cascade as every other rule: theme pack rules,
  then component rules in source order. Ordinary rules never match parts, and
  a host tag's theme defaults (`slider { … }`) size the host, not its parts.
  Parts inherit text values and custom properties from their host.
- Parts are real nodes with layout, so their sizes and margins lay out with
  flexbox. Core owns only the geometry that follows from behaviour: the fill
  ends at the value and the thumb stays centred on it at any size, including
  while a transition animates it.
- A press anywhere on a part lands on the host. Parts are never focusable and
  have no semantic node.
- Without part rules a control looks as it did before parts existed; the
  defaults are tinted with the host's `color`.

| Host | Parts |
| --- | --- |
| `slider` | `::track` (the bar), `::fill` (the track up to the value), `::thumb` (the handle) |
| `progress`, `meter` | `::track` (the bar), `::fill` (the track up to the value) |
| `checkbox`, `radio` | `::indicator` (the box or ring; when checked it draws a check mark or dot in its `color`) |
| `switch` | `::track` (the bar), `::thumb` (the knob, at the end of the track when checked) |

A `progress` or `meter` without a `value` is empty. An `indeterminate`
progress fills 30% of its track from the start; move it with keyframes on
`progress::fill`. A switch thumb glides between its ends with the thumb's
`margin` (or `all`) transition, as if a margin moved it:
`switch::thumb { transition: margin 160ms ease; }`. The checked state is the
host's (`switch:checked::track`). `progress`, `meter`, `checkbox`, `radio` and
`switch` are their own element types, so `input` and `text` rules no longer
match them; select them by their tag.

Part styles are written for a horizontal control. With `orient="vertical"`,
widths and heights, and the start/end and cross-axis margins and padding, swap
automatically, and the fill grows from the bottom.

Not to be confused with `::part(name)` in user stylesheets (§4.4), which
targets parts a module exposes on its own markup.

**Target:** `scrollbar::track`/`::thumb` and `input::placeholder`/
`::selection`/`::caret`.
A pressed thumb's `refract()` samples the backdrop image (§11), so it does not
yet magnify the track drawn in the same surface.

## 7. Theme coherence enforcement

**Status: shipped.** Token-based theming only works ecosystem-wide if modules
actually use tokens. The installed-graph source scan flags color literals
outside `var(--…)`/`prop(…)` in component `<style>` blocks as
`hardcoded_color_in_component_style` (warn severity, LSP + `mesh doctor`).
Escape hatch: a `/* mesh-allow-literal */` trailing comment for genuinely
fixed colors (brand marks). `mesh.theme.independent: true` exempts the owning
module from this warning. Hex, named and functional colours in fills, gradients,
shadows, borders, text and local custom properties are checked, including
container rules and keyframe stops. Comments, strings, URLs, `transparent` and
`currentColor` are not fixed colours. The trailing exemption applies only to
the preceding declaration on that line; token/prop expressions are exempt.
The inverse guard — unresolved token references — already exists.

## 8. Tooling

```
mesh themes list                  # installed theme packs + modes
mesh themes active                # current theme + mode
mesh themes set <id> [--mode m]
mesh themes tokens [group]        # dump effective (composed) tokens
mesh themes which <token-name>    # which cascade layer supplied the value
```

**Shipped:** `mesh-shell theme coverage [<theme>]` (default: the active theme)
prints which modules and families the theme tunes (tokens set of declared,
element rules), which declare hooks it leaves at their defaults, independent
modules, internal selectors, and `@module` targets that are not installed. The
other commands above remain targets.

The theme selector and Settings Appearance cards show counts of tuned modules,
modules using declared defaults, independent modules, and compatibility warnings
(internal selectors and absent targets). These counts describe additional theme
tuning; modules using defaults still inherit the semantic theme contract. The
selectors show whether the theme follows the shared preference or is pinned to
the active shell profile. With an active profile, **Pin to this shell** writes a
profile preference; **Use for all shells** releases that pin and writes the current
theme to the shared preference.

## 9. Element blur (`filter`)

**Status: shipped.**

`filter: blur(<len>)` blurs the element **and its whole subtree**, exactly like
a browser: the element, its background, its text, and every descendant are
rasterized into one offscreen layer, blurred as a unit, and composited back.
The blur spills past the element's own box by roughly three times the radius,
so a blurred card fades out into what is behind it instead of stopping at a
hard edge.

```css
.card.is-dismissing {
  filter: blur(6px);
}
```

What follows from the layer semantics:

- **Descendants blur with the parent.** There is no way for a child to opt out;
  paint order inside the layer is unchanged.
- **Nesting is capped.** Filters nested more than four deep paint their subtree
  unblurred and report a painter diagnostic. Each level is an offscreen plus a
  blur pass over it.
- **Radius is capped** by `shell.render.blur.max_radius` (default 96px).
  A larger radius is dropped with a diagnostic rather than rasterized.
- **Damage is layer-shaped.** Every pixel of a blurred layer depends on all the
  others, so a change anywhere inside it repaints the whole layer region, and a
  partial repaint always replays the layer's commands as a whole.

It is the most expensive style MESH can paint, because its cost scales with the
*area* covered rather than the number of elements: a 420×420 blurred subtree
costs roughly 1.3 ms per repaint on the software painter, against 0.05 ms for
the same tree unblurred. Prefer it for transient states (a dismissing card, a
modal backdrop) over permanently blurred chrome, and see
`shell.render.blur` in [08](08-settings.md) for the quality dial.

`backdrop-filter` is covered in §10.

## 10. Compositor background blur

**Status: shipped (`ext-background-effect-v1`, `org_kde_kwin_blur`, namespace
opt-in, per-element in-surface blur with clamping at surface and isolated group
edges), with bounded reuse of in-surface blur on software targets.**

Background ("frosted glass") blur behind a shell surface is a **compositor**
effect: a Wayland client never sees the pixels behind its own surface. MESH
computes blur regions from each element's `backdrop-filter` and hands them to
the compositor. These rectangles approximate rounded corners with bands and
use the accumulated transforms and overflow clip bounds from painting. Fixed
descendants start in surface viewport coordinates with the viewport clip, even
inside a scrolled or offscreen ancestor.

1. **`ext-background-effect-v1`** — preferred while the compositor advertises
   the protocol's `blur` capability (Hyprland, KWin, niri). The capability can
   arrive late or be withdrawn; MESH follows it at runtime and switches
   protocol or falls back without restarting.
2. **`org_kde_kwin_blur`** — used where only the KDE global exists (older KWin,
   some wlroots setups). This is what Qt/KDE's `enableBlurBehind()` uses.

The compositor blurs on its own renderer, so these cost MESH no pixel work.

3. **Namespace opt-in** — for compositors that blur layer surfaces by their own
   rules rather than a protocol, a surface sets `mesh.surface.blur: true`.
   MESH then appends `:blur` to that surface's layer-shell namespace, so a
   single compositor rule targets every opted-in MESH surface. On Hyprland:

   ```
   # ~/.config/hypr/hyprland.conf
   decoration { blur { enabled = true } }
   layerrule = blur, :blur$
   layerrule = ignorealpha 0.2, :blur$
   ```

   The rule blurs the whole surface wherever its alpha passes the threshold,
   independent of `backdrop-filter`. The suffix is kept when a protocol is
   available, because the namespace is a stable name compositor rules match;
   on a compositor that supports either protocol, leave the rule out, or the
   rule's blur applies in addition to the regions.

For the blur to be *visible*, the surface must be translucent where you want it
(a frosted `background-color` with alpha < 1) and must not mark that area
opaque; a solid fill or an opaque `box-shadow` painted behind a translucent
fill will hide it.

**In-surface content.** *Shipped.* A compositor never sees MESH's own pixels,
so whatever MESH painted beneath a frosted element in the same surface is
blurred by MESH. The filtered pixels replace the original backdrop within the
frosted shape, preserving uniform translucent coverage. At the surface edge
the kernel extends the nearest backdrop pixel. The choice is made per element:

| Beneath the element | Pixel work |
| --- | --- |
| Nothing painted in the surface (typically a surface root) | None. The desktop part goes through the compositor region. |
| In-surface content, compositor protocol bound | MESH blurs the in-surface content; the compositor blurs the desktop through the exported region. |
| In-surface content, no protocol | MESH blurs the in-surface content; the desktop part is blurred only by a namespace rule. |

Blurring the two parts separately approximates one blur over both, since blur
does not commute with alpha compositing. It is the best a client can do
without reading the screen. When the painter cannot blur at all, the element
paints flat and records a diagnostic.

A partial repaint that touches an in-surface frosted element's read region (its
box inflated by three times the radius) repaints that whole region. The buffer
under the element holds the previous frame's blurred output rather than the raw
backdrop, so a smaller repaint would blur against stale or missing pixels.
If that repaint reaches another blur or filter layer, it also includes that
layer’s input until every affected region is covered. Partial and full repaints
therefore produce identical pixels, and a change inside
a large frosted panel costs a repaint of the panel. Frosted roots over an empty
buffer have no read region and keep small repaints small.

Opacity applies once to the element and its descendants. A leaf with only a
solid background can apply opacity to that fill directly. Overlapping paints,
filters and blend modes keep their group.

Inside an opacity, blend or foreground-filter group, a descendant reads earlier
content in that group. The blur clamps at the group bounds even on a partial
repaint. Content outside the group cannot supply its backdrop.

An element with its own blur and group opacity samples the parent backdrop
when its descendants use ordinary compositing. The renderer interpolates the
completed group with the original premultiplied pixels, so opacity applies
once to the blur, the element and any children extending beyond its box.

*Target:* parent-backdrop sampling for blend groups, foreground filters, and
opacity groups containing descendants that also read or blend with a backdrop.

On a software pixel buffer, a fully visible, untransformed pane in the root
layer can reuse its blur when the pixels under the entire filter kernel match
the previous input. This includes translucent pixels at rounded edges. Each
buffer keeps up to eight entries within 8 MiB, with a 64 MiB limit across
buffers. Profiling reports hits, misses, evictions and resident bytes for the
paint target. A cacheable pane covering at least 65,536 device pixels reports
a painter diagnostic after 16 consecutive input mismatches. Reuse re-arms
the diagnostic. GPU residency and reuse of foreground filter layers remain
targets in the [blur engine plan](../../.planning/todos/pending/2026-09-30-in-surface-blur-engine.md).

Popovers promoted to `xdg_popup` inherit their parent layer surface's blur on
compositors that blur layer popups.

**Native scrolling — shipped.** `scroll-area`, `scroll` and `scroll-view` start
with column layout, `overflow-x: hidden` and `overflow-y: auto` in core before
theme and authored declarations apply. A bounded viewport with overflowing
content needs no script or event handler. Core owns wheel and touchpad input,
momentum (whose offsets land on device pixels), offset clamping, scrollbar interaction, clipping, and promoted-surface
coordinate mapping. Authors choose geometry and can explicitly override axes
and layout through the normal style cascade.

Rounded overflow clips constrain descendant painting and point hit testing,
including retained scrolling content. Promoted popup buffer bounds apply these
clips before measuring descendant effects, so offscreen scroll rows do not
resize or reposition the popup buffer. Background images and gradients follow
normalized corner radii. Partial damage repaints reproduce full-paint edge
coverage, including content at a fractional scroll offset, whose pixels also
survive whole-pixel scroll shifts. After a shift, the renderer repaints stationary
overlays and glass rims at their anchored positions and wherever their pixels
were copied. Pixels outside the damage region remain untouched.

Transitions between pixel, percentage and intrinsic lengths use the layout
measurements of their source and target styles; between two percentages they
interpolate the percentage, which layout resolves on every frame. Reversing an interrupted
transition shortens its duration by its eased progress, including repeated
reversals; the authored target is restored when the transition completes.
Animations are sampled before layout, so a layout-affecting value (width,
padding, border width, …) is laid out in the frame that samples it, and a transition that
starts in a frame shows its start value in that frame. Layout positions remain
rounded to whole logical pixels.

A hovered element stays `:hover` while the pointer is inside its untransformed
layout box and no other element is hit there, so a hover transform that moves
it out from under a resting pointer (a lift or a shrink) cannot toggle hover
every frame. Entering hover still uses the transformed box. Browsers have no
such rule; MESH has no descendant combinators for the usual wrapper workaround.

## 11. Liquid glass (`backdrop-filter: refract()`)

**Status: shipped (in-surface Skia runtime shader on background-layer
surfaces; compositor blur plus rim and grain elsewhere); multi-output, foreign exclusive
zones and a source built from MESH's presented frames are targets.**

Compositor blur (§10) can only blur what is behind a surface; it cannot bend
it. Refraction needs pixels MESH holds itself, so it samples one **backdrop
source**: the image at `shell.render.backdrop.image`, cover-fit to the output.
A profile that uses liquid glass normally also paints that image as its
wallpaper (`@mesh/glass-wallpaper`).

A wallpaper file is not evidence of what lies behind a desktop widget: another
client may paint the active wallpaper, and compositor placement can differ from
the predicted origin. Only background-layer surfaces retain the image route
(for the wallpaper itself). Every other surface uses actual compositor blur:

| Surface layer | `refract()` element |
| --- | --- |
| `background` (wallpaper) | Painted client-side from the configured source: blurred, refracted and dispersed. No compositor region. |
| `bottom`, `top`, `overlay` | Its `blur()` takes the ordinary backdrop route (§10): the compositor blurs the real backdrop and MESH blurs in-surface content beneath. MESH paints only the rim highlight; there is no displacement or dispersion. |

Desktop widgets and glass above windows follow the real backdrop without a
wallpaper-image offset.

Plain wallpaper draws can sample the decoded image directly when the source
fits the output's pixel budget and the draw aligns with the output pixel grid.
The output still uses the same centered cover fit. A wallpaper-backed lens
reads its prepared image, so ordinary repaint damage stays local. A repaint
that touches a rounded lens corner covers the visible lens box to preserve its
edge pixels.

Client-painted blur, rims and refraction follow the pane's transform and
ancestor clips at the output scale. A moving or rotated lens samples the
wallpaper in output coordinates. Sparse repaints of a transformed lens
include its visible bounds to preserve antialiased edge coverage.

**Compositor glass.** Real refraction of what lies behind a non-background
surface can only be drawn by the compositor. On Hyprland the third-party
[hyprglass](https://github.com/hyprnux/hyprglass) plugin does this for layer
surfaces whitelisted by namespace; with `mask_mode = contour` every shape MESH
draws gets its own lens edge. The shipped `liquid-glass` theme is written for
it: its materials are `blur() refract(0px 0px)`, so MESH exports blur regions
and paints no rim, grain or refraction of its own, fills keep an even alpha
above the contour threshold and shadows stay below it. Without the plugin the
same theme falls back to compositor blur.

**Shipped:** a theme states whether the plugin should draw behind MESH
surfaces with `recommends.compositor_glass` (`true` for `liquid-glass`, `false`
for the solid Material-style themes). `mesh.theme` publishes the active value as
`compositor_glass`; `@mesh/glass-bar` forwards it to `mesh.wm.set_glass_enabled`,
which the Hyprland backend applies by toggling hyprglass's layer glass. A theme
that omits it leaves the compositor as configured. Without a live source, they retain blur and rim lighting
but omit displacement and dispersion. Promoted popups follow the same route.
`mesh.theme.set_backdrop_image { path }` (`service.theme.control`) selects an
absolute image file, writing where the other appearance settings go, and
repaints every surface. Reapplying the setting after replacing the file at the
same path refreshes the wallpaper and its prepared lens images. The
`mesh.theme` state publishes the path as `backdrop_image`.

```css
.card {
    backdrop-filter: blur(6px) refract(40px 30px) dispersion(4px) grain(0.06);
}
```

| Function | Meaning |
| --- | --- |
| `blur(<px>)` | Blur of the sampled source. |
| `refract(<depth> [<edge>])` | A convex glass slab `depth` pixels thick with an `edge`-wide bezel (default `depth`). Inside the bezel the sample point is where a vertical ray, refracted at index 1.5 by the bezel's squircle slope, reaches the back face, so content bends strongly at the rim and the centre stays undistorted. `refract(0px 0px)` paints the source unrefracted. |
| `dispersion(<px>)` | Red/blue channel separation proportional to the refraction displacement (about 3% per pixel), so fringing is strongest at the bezel and absent in the centre. The image-backed lens preserves alpha from the central refracted sample. |
| `grain(<opacity>)` | Stable device-pixel noise over the backdrop. The repeating 256×256 pattern stays aligned to the surface pixel grid when the element moves, scales or rotates on CPU and GPU. Opacity is clamped to 0–1. Zero disables it. Grain without a bezel adds no edge highlight. |

On a source-sampling surface, an element with `refract()` is painted
client-side under its own background and border (`ApplyBackdropRefraction`)
and is never exported as a compositor blur region. Elsewhere its rim
highlight and grain (`ApplyBackdropRim`) are painted over the blurred backdrop, under the
element's own background. Either way the rim gets a soft top-left highlight
when `edge` is non-zero. Without a backdrop source, a source-sampling element
paints only its own background.

**Placement.** Layer-shell never tells a client where its surface is, so the
shell predicts each surface's origin from its anchor, margins and the
exclusive zones of MESH's own higher-layer surfaces on the same edge and
active Wayland output. Surfaces awaiting output placement contribute no zone. The
prediction is exact when MESH owns every exclusive zone on that edge; another
client's panel shifts the real surface and misaligns the sampled image.

**Full-output surfaces.** A top/bottom surface whose root is `height: 100%`
spans the output (anchored to all four edges), and `exclusive-zone: ignore`
(layer-shell `-1`) keeps it under every other surface's zone — the wallpaper
shape.

## 12. Background gradients and box shadows

**Status: shipped.** `background` accepts a solid theme-compatible CSS color,
`none`, a supported relative `url(...)`, `linear-gradient(...)` or
`radial-gradient(...)`.
The shorthand resets both the background color and image/gradient; use
`background-color` or `background-image` to change only that part.

A relative `url(...)` asset path resolves against the directory of the
stylesheet that declares it — the component file's directory for `.mesh`
style blocks (local imports resolve against the imported file's own
directory) and the theme stylesheet's directory for theme packs, following
GTK's model, including inside a theme's `@module` blocks. Absolute paths, URL
schemes, `data:` URIs, and paths escaping the declaring directory pass through
untouched, and `var(--token)` / `prop(...)` references keep their runtime
resolution order. Style resolution paints an absolute path only when this
rewriting produced it; an authored or runtime-supplied absolute path paints
nothing.

Gradients take at least two color stops. Every stop uses the same CSS color
parser as theme colors, including hex, named colors, transparent, and
supported functional colors such as `rgb()`, `rgba()`, `hsl()` and `hsla()`;
functional-color commas do not separate stops. Each stop may carry one
percentage position — the CSS defaults apply (first 0%, last 100%, unpinned
middles evenly between their pinned neighbours) and a position at or below
its predecessor pins equal to it, producing a hard band.

Linear gradients default to `to bottom`; an explicit direction is one of
`to top|right|bottom|left` and their two-keyword corners, or an angle in
`deg` or `turn` (0deg points up, increasing clockwise). The plain
`to bottom` form without authored positions keeps its legacy evenly spaced
lowering. Radial gradients accept `[circle|ellipse]` and one extent keyword
(`closest-side`, `closest-corner`, `farthest-side`, `farthest-corner` — the
default), and an optional `at` position from `center`, the edge keywords,
or percentage coordinates. Still outside this profile: repeating gradients,
`conic-gradient`, length stop positions, explicit radial radii, and multiple
background layers.

`box-shadow` accepts comma-separated shadows, with the first painted on top.
Each shadow has two offsets, optional blur and spread lengths (pixels or unitless
pixel values), and an optional theme-compatible CSS color before or after the
lengths. The existing omitted-color default is half-alpha black; negative blur
is clamped to zero. `none` clears the entire list. Malformed lists clear the
shadow value rather than painting a valid prefix. `inset` is parsed but inset
painting remains unsupported. Additional shadow layers are not interpolated by
the existing single-shadow animation contract.

```css
.panel {
  background: linear-gradient(#152238, rgb(30, 60, 90), transparent);
  box-shadow: 0 2px 6px rgba(0, 0, 0, 0.3), 0 8px 20px navy;
}
```

CPU painting preserves the existing two-stop and single-shadow raster behavior.
All stops and shadows participate in retained paint signatures; all outer shadow
extents participate in damage bounds. Rounded gradients preserve exact pixels
between full and partial repainting.

`outline` draws a solid ring `outline-offset` outside the border box, following
the border radius grown by that offset. It never affects layout, and its extent
participates in damage bounds like an outer shadow. The shorthand takes a width,
a style and a color in any order (width defaults to 3px, color to `color`);
`outline-width`, `outline-color`, `outline-offset` and `outline-style` set one
part. `none` and `hidden` remove it; every other style draws solid. Outlines are
not animated.

**Platform focus ring.** Beneath every theme pack, module stylesheet and user
stylesheet, the core applies
`:focus-visible { outline: 2px solid var(--color-focus-ring); outline-offset: 2px; }`,
so keyboard focus is visible on every element without styling. Later rules win
as usual; `outline: none` in a `:focus-visible` rule removes the ring for a
control that draws its own indicator.

## 12.1 Corner shapes (`corner-shape`)

**Status: shipped (subset).** `corner-shape` selects the curve drawn for each
`border-radius`: `round` (the default) or `scoop`, which curves the corner
inward around the box's corner point and removes that quarter disc from the
box. The shorthand takes one to four keywords in `border-radius` order;
`corner-top-left-shape` and the other three longhands set one corner. Other
CSS keywords (`bevel`, `notch`, `squircle`, `superellipse()`) resolve to
`round`.

Paint, compositor blur and hit testing preserve fractional radii that fit. If
two radii exceed their shared side, all four shrink in the same proportion.
Oversized rounded fills and border rings retain antialiased edge coverage
when a small damage rectangle crosses an arc.
Glass refraction and rim lighting follow the fitted per-corner radii, including
round arcs that extend past the pane’s centerline.

A scooped corner clips the element's own painting: background, gradient,
border and `backdrop-filter`. The border follows the scoop's inward arc, with
the mean width of the two edges that meet there. A refracting wallpaper pane
bends its source along the inward arc, and a compositor-backed pane lights
the same arc. With `overflow: hidden`,
descendants are clipped to the scooped shape, and pointer hit testing through
that clip excludes the scoop. Outer `box-shadow`s are kept out of the scoop,
and compositor blur regions leave it out. A panel that extends beyond the
surface keeps its original corner positions in the visible part of the blur region.
Compositor blur also follows transformed pane outlines and their rounded or
transformed overflow clips. Viewport-fixed descendants start at the viewport clip.

```css
/* A concave foot: the shelf's glass sweeps out into the screen edge. */
.flare-left {
  width: 30px;
  height: 30px;
  border-top-left-radius: 30px;
  corner-shape: scoop;
}
```

Radii follow CSS overlap scaling: only adjacent radii that together exceed
their side scale down, so one corner may span the whole side.

## 12.2 Programmable materials

**Shipped:** the `material` attribute evaluates a SkSL fragment body over an
element's offscreen rendering. It samples the element and its descendants with
`source.eval(p)`. Material layers can nest for successive passes. Layout,
keyboard focus, hit testing, and accessibility continue to use the element tree.

The shader receives `p` as a paint-target pixel coordinate, `bounds` as the
element's device-pixel `(x, y, width, height)`, and `tint` as the normalized RGBA
value of the computed CSS `color`. Bind `material-time` and `material-values`
from Luau to supply a float `time` and up to four whitespace-separated floats in
`values`. Omitted or invalid numbers become zero. The shader returns
premultiplied RGBA. A material never starts a clock on its own.

```html
<box class="accent" material={scanlines} material-time={phase}>
  <text>Playback</text>
</box>
```

```lua
scanlines = [[
    half4 pixel = source.eval(p);
    float line = step(0.5, fract((p.y - bounds.y) / 4.0 + time));
    return half4(mix(pixel.rgb, half3(tint.rgb) * pixel.a, half(line * 0.15)), pixel.a);
]]
phase = 0
```

Fragment bodies are limited to 2 KiB and loop-free SkSL with scalar/vector
expressions, local assignments, conditionals, and returns. Layer depth and
output size are bounded. Invalid or over-budget
materials paint their subtree normally and report a painter diagnostic.
The default input is the node's own layer. Sampling uses transparent pixels beyond
that layer, and output is clipped to its painted bounds. Foreign surface
pixels are only available through a separate, authorized source.

**Shipped:** a painted element with `render-source="name"` supplies its
subtree to a material on the same component instance and surface.
`material-source="name"` selects that source instead of the material node's
own output. The source is scaled into the consumer's full box before applying
damage clips. Sources and consumers can appear in either paint order.

```xml
<box render-source="preview"><text>Playback</text></box>
<box class="preview-reflection" material={reflection} material-source="preview" />
```

The producer still paints at its authored location. Its snapshot is limited
to the producer's box and uses transparent pixels outside its visible
content. Capture is bounded to 16 names per surface, with aggregate per-pass
pixel and command limits. Partial repaints record only inputs sampled by the
selected materials. All producers still count toward admission in declaration
order. Unchanged painted sources preserve damage local to unrelated edits.
Source names must be unique within the owning
component instance. A source cannot sample another named source or read a
backdrop. Missing, ambiguous or unsupported sources emit a diagnostic and
leave the consuming subtree unfiltered.

**Shipped:** add `render-target="width height"` to a named producer to lay it
out in a dedicated viewport at `(0, 0)`. Both dimensions are integers from 1
through 2048 in logical pixels. The target occupies no space in the surface
layout and participates in paint only through sampling. It contributes no
pointer, focus, accessibility, or child-surface targets. Its viewport sets the
root's dimensions and clips its output. Descendants use normal layout and text
measurement within that viewport. A target under a hidden ancestor is unavailable.

Named producers are private to their component instance by default. Setting
`render-export="true"` makes the name available to the embedding component on
the same presentation surface. The embedding tag must declare a literal
`render-import="export=alias"` before its component can sample that alias via
`material-source`. A bare name imports it under the same name. List multiple
imports with spaces. Names in import declarations consist of up to 64 ASCII
letters, digits, underscores or dashes. An alias resolves only against an
explicit export of that mounted child. Removed, private, ambiguous, and
unavailable exports use the usual missing-source fallback. Targets and aliases
share the surface's capture and command budgets. The renderer also limits
imports to 16 and standalone layout to 16,384 authored nodes per pass.

## 12.3 Authored vector geometry and masks

**Shipped:** a path shape uses SVG path data and an optional view box. Its
fill rule applies to rendering and hit testing, including cutouts. Focus
outlines follow the path. Shape fills use the normal background color,
gradient, or image. A path shape can clip its descendants' painting and
pointer targets with `clip-children`. Viewport-fixed descendants keep their
own coordinate space. Backdrop effects inside a path mask sample in-surface
content so a rectangular compositor blur region cannot fill a cutout.

Text with a baseline path uses the first contour and keeps the existing
single-line shaping and text semantics. See [vector elements and path
attributes](../frontend/elements.md#vector-paths).

## 13. Tooltips

**Status: shipped.** Tooltips are shell-painted overlay chrome, not elements,
so a theme styles them with one `tooltip {}` rule instead of component CSS.
Values may use `var(--…)` tokens.

```css
tooltip {
  /* chrome */
  background: var(--color-surface-container-high);
  color: var(--color-on-surface);
  border: 1px solid var(--color-outline-variant);
  border-radius: var(--radius-sm);
  padding: 5px 8px;            /* one value, or vertical horizontal */
  font-size: 12px;
  font-weight: 500;
  max-width: 320px;            /* text wrap width */
  /* placement and timing */
  position: bottom;            /* top | bottom | left | right | cursor | auto */
  gap: 6;
  delay: 300;
  cursor-offset-x: 14;
  cursor-offset-y: 18;
  animation: tooltip-enter var(--animation-duration-short) ease-out;
}
```

`background-color`, `border-color` and `border-width` are accepted as
longhands. Colours the rule omits follow `--color-surface-container`
(background), `--color-surface-container-high` (border) and
`--color-on-surface` (text). The text uses the active UI font family at line
height 1.3; the border is drawn outside the box. Metrics are clamped to the
surface's tooltip overlay reserve: `max-width` to 320px, `padding` to 12px and
`border-width` to 4px. The `animation` names a theme `@keyframes` rule whose
stops may declare `opacity` and `transform` (`scale()`, `translate*()`).

Placement resolves in three steps: the theme's `position` (the
`shell.tooltip.position` setting when the theme sets none), then the hovered
element's own `tooltip-anchor` property, then a flip to the opposite side when
the chosen side would overflow the element's clipping container:

```css
.dock-tile { tooltip-anchor: top; }
```

A layer surface reserves tooltip space only below and to the right of its
content, and drops that reserve on the axis of a bottom or right anchor; a
window reserves none. When the placed tooltip does not fit inside its surface,
the shell presents it as an `xdg_popup` anchored to the element instead of
painting it in place. The popup takes the placed side as its anchor and
gravity, keeps `gap` from the element, flips across the element when the
output edge is in the way, slides along it, and accepts no pointer input. A
bottom dock's tooltip therefore shows above its icons with either anchor.
Cursor placement always paints in place.

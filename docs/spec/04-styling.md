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
   A surface's root takes its `color`, so text that sets none is drawn in
   the theme's text colour.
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
        "modes": { "dark": "themes/dark/theme.css", "light": "themes/light/theme.css" },
        "context": { "density": "compact", "glyphs": ["ascii", "label"] }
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

### 2.0 Theme inheritance (`extends`)

**Status: shipped.** A theme contribution may name one base theme by its
scoped id and then supply only what differs:

```json
"themes": [{
  "id": "nord", "label": "Nord", "tokenContract": "1.2",
  "extends": "@mesh/material:material",
  "modes": { "dark": "theme.css" }
}]
```

- The base loads first and the derived CSS is composed over it: root tokens,
  element and `@module` values replace the base's one by one, `@keyframes`
  replace by name, and state, part and class rules follow the base's rules.
  A base may itself extend another theme; the chain composes base first.
- Each derived mode composes over the base's mode of the same name, or over
  the base's default mode when the base has no such mode.
- A base in another module must be listed in the theme module's
  `mesh.uses.modules`, so installs report it and uninstall refuses to remove
  it (`theme_extends_undeclared_module` otherwise).
- A value that does not name `<module>:<theme>` is a manifest error. A base
  that is not installed (`theme_extends_missing`) and a cycle
  (`theme_extends_cycle`) are graph diagnostics; the theme still loads with
  the part of its chain that resolves.
- Contract completeness, local palette variables, `theme coverage` and theme
  hot reload all follow the chain: a role or `@module` block the base supplies
  counts for the derived theme, and editing the base reloads it.

Theme CSS supports a restricted selector surface: `:root`, `node`, semantic
element selectors, and supported pseudo-states. Native control parts (`slider::thumb`) are
semantic too (§6.2). Module-specific selectors
belong in module scopes (§4), not global theme rules. Components compose transitions from duration and curve tokens. Legacy
`animation.default.*` shell recipes are retired and are outside the semantic
contract.

### 2.1 Semantic token contract

**Status: shipped, version 1.5.** The authoritative machine-readable vocabulary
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
vocabulary. A theme may declare local palette variables and use them internally. Selectable
text resolves both selection color roles, including aliases, before painting.

Each theme contribution declares the contract version it was written
against, e.g. `tokenContract: "1.2"`. Removing or changing a role's meaning
requires a new major contract. A minor version only adds roles, and every role
added after 1.0 carries a platform `default` written in older roles (1.1 adds
`--color-focus-ring` = `var(--color-primary)`, `--animation-lift-hover` and
`--animation-lift-press` = `0px`; 1.2 adds the material and window groups
below; 1.3 adds the rhythm, target and label roles and the context vocabulary
below; 1.4 adds the window title bar roles below; 1.5 adds the window
motion, opacity, rule and further title bar roles, and `--focus-ring-width`,
the thickness of the platform focus outline, `2px` by default). A theme declaring any minor version of the
current major is therefore complete: roles it omits take their defaults,
resolved against that theme's own values, with `ContractDefault` provenance.
Only roles without a default are required of the declared version.

**Material group (1.2).** The surface tiers shared by Glass components,
Settings, the launcher and other base apps are contract roles. Their defaults
are opaque, so a theme that sets none of them draws solid tonal surfaces with
no backdrop effects; a theme that wants glass sets the backdrop values.

| Role | Default |
| --- | --- |
| `--material-surface-{pill,dock}` | `var(--color-surface-container-high)` |
| `--material-surface-panel` | `var(--color-surface-container)` |
| `--material-surface-control` | `var(--color-secondary-container)` |
| `--material-surface-{flare,lens}` | `var(--color-surface-container-highest)` |
| `--material-backdrop-{pill,card,dock,panel,flare,lens}` | `none` (whole `backdrop-filter` values) |
| `--material-shadow-{pill,lens}` | `none` |
| `--material-shadow-card` | `0 20px 48px` of `--color-shadow` at 45% |
| `--material-shadow-dock` | `0 -6px 24px` of `--color-shadow` at 35% |
| `--material-rim` | `--color-outline-variant` at 25% |
| `--material-rim-inset` | `var(--color-outline-variant)` |

The `@glass/material` family's tokens of the same tiers
(`--glass-surface-pill`, `--glass-backdrop-panel`, `--glass-rim`, …) default
to these roles (§4.1).

**Window look (1.2).** The `--window-*` group describes the compositor's
application windows, the part of the desktop's look MESH does not draw. A
theme states it like any other role; `@mesh/hyprland-config` turns it into
Hyprland decoration ([compositor guide](../guides/compositor-integration.md#window-look)).
Each default reproduces the decoration the provider derived before the group
existed, so a theme that sets none keeps its windows.

| Token | Kind | Default | Meaning |
| ----- | ---- | ------- | ------- |
| `--window-radius` | length | `var(--radius-lg)` | Corner radius; `0` gives square windows |
| `--window-border-width` | length | `var(--border-width-thin)` | Border width |
| `--window-border-active` | color | `color-mix(in srgb, var(--color-primary) 80%, transparent)` | Focused window's border |
| `--window-border-inactive` | color | `color-mix(in srgb, var(--color-outline-variant) 50%, transparent)` | Other windows' borders |
| `--window-gap-inner` | length | `var(--spacing-xs)` | Space between windows |
| `--window-gap-outer` | length | `var(--spacing-sm)` | Space to the screen edge |
| `--window-shadow` | shadow | `var(--shadow-umbra-lg)` | First layer of a CSS box shadow; `none` draws none, a zero blur draws a hard offset shadow |
| `--window-blur` | length | `var(--effect-backdrop-blur-surface-radius)` | Blur radius behind translucent windows; `0` turns it off |

**Window motion, opacity and rules (1.5).** `auto` and the neutral numbers
leave the compositor's own value, so a theme that sets none changes nothing.

| Token | Kind | Default | Meaning |
| ----- | ---- | ------- | ------- |
| `--window-opacity-active`, `--window-opacity-inactive` | number | `1` | Window opacity, not below `0.4` |
| `--window-dim-inactive` | number | `0` | How much unfocused windows are dimmed, up to `0.8` |
| `--window-animation-open`, `--window-animation-close` | keyword | `auto` | `auto`, `none`, `fade`, `pop`, `slide` or `genie` |
| `--window-animation-workspace` | keyword | `auto` | `auto`, `none`, `fade`, `slide`, `slide-vertical` or `slide-fade` |
| `--window-animation-duration` | duration | `var(--animation-duration-medium)` | Length of a window opening |
| `--window-animation-curve` | curve | `var(--animation-curves-bezier-standard)` | A `cubic-bezier()` or `linear` |
| `--window-rules` | window rules | `none` | Comma-separated rules for kinds of windows, single applications and MESH surfaces, in the [rule vocabulary](../guides/compositor-integration.md#window-rules) |

Values are plain lengths, colors, keywords and `var()` references to other
roles; the provider resolves references against the active theme and ignores a
value outside its kind. A shell may lay its own values over the theme's
(`shell_window`, `shell_rules`), and the user's `window` and `window_rules`
beat both one by one; a user token override of a `--window-*` role works like
any other token override.

**Window title bars (1.4).** Hyprland draws no title bars; the
[mesh-titlebars plugin](../guides/compositor-integration.md#title-bars) draws
them in the look these roles state. `--window-titlebar-display` (1.5) is what
asks for them; without it the others only shape the bar a user or shell turns on.

| Token | Kind | Default | Meaning |
| ----- | ---- | ------- | ------- |
| `--window-titlebar-display` (1.5) | keyword | `none` | `bar` gives windows title bars |
| `--window-titlebar-height` | length | `28px` | Bar height |
| `--window-titlebar-background` | color | `var(--color-surface-container-high)` | Focused window's bar |
| `--window-titlebar-background-inactive` | color | `var(--color-surface-container)` | Other windows' bars |
| `--window-titlebar-background-end`, `--window-titlebar-background-inactive-end` (1.5) | color | the matching background | Lower end of a vertical gradient |
| `--window-titlebar-line` (1.5) | color | `transparent` | Hairline between bar and window |
| `--window-titlebar-align` (1.5) | keyword | `left` | `left` or `center` |
| `--window-titlebar-icon` (1.5) | keyword | `show` | `show` or `none` |
| `--window-titlebar-buttons` (1.5) | keyword | `right` | Side of the buttons, `left` or `right` |
| `--window-titlebar-button-shape` (1.5) | keyword | `glyph` | `glyph`, `box`, `dot` or `text`; skin images replace it |
| `--window-titlebar-button-close`, `-minimize`, `-maximize` (1.5) | color | error, secondary and primary roles | Button colors of the `dot` shape |
| `--window-titlebar-text` | color | `var(--color-on-surface)` | Title and drawn buttons, focused window |
| `--window-titlebar-text-inactive` | color | `var(--color-on-surface-variant)` | The same, other windows |
| `--window-titlebar-text-shadow` | color | `transparent` | One-pixel shadow under the title |
| `--window-titlebar-font` | font family | `var(--typography-family)` | Title font |
| `--window-titlebar-skin` | fill | `none` | `url()` of `title-active.png` in a directory of bar, frame and button images, relative to the stylesheet; replaces the drawn bar |
| `--window-frame-width` | length | `0px` | Frame the bar draws around the window's other sides; above zero it replaces the border, and the window's corners are square |

**Rhythm, target and label roles (1.3).** Six scalar roles a design language
sets once and every component reads. `rhythm` and `control` are reserved token
namespaces from this version.

| Token | Kind | Default | Meaning |
| ----- | ---- | ------- | ------- |
| `--rhythm-unit` | length | `4px` | The spacing step gaps and paddings are multiples of |
| `--rhythm-baseline` | length | `4px` | The vertical grid text lines sit on |
| `--typography-scale-ratio` | number | `1.2` | Ratio between adjacent type sizes |
| `--control-target-min` | length | `32px` | Smallest pointer and touch target |
| `--typography-label-transform` | keyword | `none` | Case treatment for labels |
| `--typography-numeric-features` | keyword | `tnum` | Font features for figures |

**Scrollbar roles (1.3 / 1.5).** Five roles governing scrollbar appearance and
layout reservation (§6.2); the defaults equal the built-in overlay look
with `--color-on-surface` as the bar colour. There is no hover token or
shipped hover rule: any `:hover` rule in a theme makes every component depend on
hover state, so no shipped theme has one; a theme that accepts that cost may
write `scroll:hover::thumb`.

| Token | Kind | Default | Meaning |
| ----- | ---- | ------- | ------- |
| `--scrollbar-thickness` | length | `6px` | Bar thickness (`width` of the track) |
| `--scrollbar-radius` | length | `3px` | Corner radius of track and thumb |
| `--scrollbar-track-color` | color | `on-surface` at 20% | Track fill |
| `--scrollbar-thumb-color` | color | `on-surface` at 64% | Thumb fill |
| `--scrollbar-gutter` | keyword | `auto` | Default `scrollbar-gutter` on scroll containers (`auto`, `stable`, `stable both-edges`; added in 1.5) |

**Context vocabulary (1.3).** The contract's `context` map names the keys of
the inherited context set every node carries (§6.1, context rules), with each
key's values, default and fallback chain:

| Key | Values | Default | Fallback |
| --- | --- | --- | --- |
| `orientation` | `horizontal`, `vertical` | `horizontal` | |
| `edge` | `top`, `bottom`, `left`, `right`, `none` | `none` | |
| `form` | `glyph`, `compact`, `regular`, `expanded` | `regular` | `glyph` → `compact` → `regular`; `expanded` → `regular` |
| `density` | `compact`, `regular`, `spacious` | `regular` | |
| `glyphs` | `icon`, `label`, `both`, or a writer's own leading value | `icon` | the writer's list |
| `motion` | `full`, `reduced`, `none` | `full` | `reduced` → `none` |
| `content` | `essential`, `useful`, `detail` (ordered) | derived from `form` and `density` | a tier includes every tier below it |

A key's resolved value is an ordered list: the value, then its fallback chain.
`content` has no default of its own: until something writes it, it is read
from the contract's `form` × `density` table (`regular` × `regular` gives
`useful`). Keys spelled `@scope/module.key` are private to that module and are
not checked against the contract.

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
  "sounds": ["@mesh/sounds-glass"],
  "composition": "@glass/desktop"
}
```

`sounds` lists sound themes in order. The first installed one supplies the
sounds while this theme is active and the user has not chosen one; selecting
the theme writes nothing for it ([13 §3](13-sounds.md#3-resolution)).

`composition` names the composition module the theme is designed for. It is
advisory: selecting a theme never switches profile. `mesh.theme.themes[]
.recommends.composition` publishes it, and Settings offers to switch to the
profile of the same short name and shows the glass-strength controls only when
the active theme recommends `@glass/desktop`. The shipped `material` theme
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

`context` is optional: the context keys this design language writes at every
surface root (§6.1, context rules). An unknown key or value is skipped and
reported by the graph as `unknown_context_key` or `unknown_context_value`.

```
1. active theme pack root tokens (per active mode), composed over the themes
   it extends (§2.0), + contract defaults for omitted roles
2. module and token-family mesh.theme declarations (module-scoped defaults)
3. the pack's @module blocks (the theme tuning a module or family)
4. user token overrides  (from the settings store, 08)
```

**Shipped:** the order above, contract defaults, and token-family sharing. A
module's own declaration of a name shadows the same name from a family.

**Shipped:** the pack's `@context` token layers (§6.1) apply between steps 3
and 4. The layers the surface-root context set satisfies are folded into the
token map when the theme is composed, with `ContextLayer` provenance; a user
token override still wins. A change to the root set (the language's `context`,
`shell.theme.context`, `compose.context`) is a new theme revision and nothing
else.

- No compiled cache artifact; recomposition happens on theme/mode switch,
  module (un)install, and settings change, then `ThemeChanged` fires and
  surfaces re-resolve `var(--…)` on the next frame. No module code runs
  during a swap.
- A visible surface can keep its authored tree across a palette change.
  The first paint resolves the new root font, context, module styles and
  component props together, without starting local transitions from the
  previous palette. A change to module token names requires recomposition
  because it can change which module owns a reference passed through a prop.
- Uninstalling a module simply drops its layer; remaining references to its
  tokens become unresolved-token warnings, one per token and theme revision.
- A profile switch restyles only the incoming profile's surfaces. The
  outgoing profile's surfaces keep the theme and icon pack chains they were
  mounted with until they retire, so their exit frames keep their own
  module tokens. **Shipped.**
- An appearance switch crossfades instead of snapping. **Shipped** for theme,
  mode, token patches, font family, icon pack and wallpaper selection, and
  for a settings-file reload that changes any of them. Each visible surface
  keeps the frame it showed before the switch and mixes it into the new
  frames as `w · old + (1 − w) · new`, with `w` falling from 1 to 0 over the new
  theme's `--animation-duration-appearance` (contract 1.3, default `180`) on
  `--animation-curves-bezier-standard`. The new tree takes input at once; the
  old frame is pixels only. Open, presented popovers and tooltips follow
  the same transition. When a surface changes size, the old frame stays
  at its natural resolution, aligned with its pinned edges or popup
  trigger. Newly exposed space fades in from transparent. Hidden, closing
  or unpresented popups do not start a fade. While the new frame still
  waits for a resource it asked for, such as an icon of the new pack, the
  old frame stays up and the fade starts when the resource arrives, at most
  250 ms later, so the icon fades in with the rest. Reduced motion, a duration
  of `0` and theme source hot reload keep the instant swap. A profile
  switch hands off between outgoing and incoming shells separately.
- The base shell defaults pack is the template and recovery point: creating a
  theme = copy base, edit `theme.css`, select in settings.

Per-node resolution order (shipped):

```
ComputedStyle::default()
→ base shell defaults → active theme node → active theme tag rule
→ module-scope node → module-scope tag rule
→ local stylesheet rules → pseudo-state rules → inline styles → user part rules
```

Local stylesheet rules are the `<style>` blocks of every module rendered in
the surface: the surface module, the modules it imports and the modules whose
contributions fill its slots. Each module's rules match only nodes that
module's templates authored (§6.1).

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
  module ID that prefixes it. In CSS the qualified name is a CSS-escaped
  custom property (`var(--\@mesh\/weather\.weather\.color\.sunny)`); the
  runtime writes this form for prop values that cross a module boundary
  ([03 §3.1](03-components.md#31-three-projections)), and it resolves to that
  module's token in any subtree.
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
`@glass/material`'s `--glass-rim`). Doctor and the LSP accept reads of
family tokens in the modules that use the family. A family that becomes
widely shared is a candidate for a future contract minor version.

The shipped `@glass/material` family exposes
`--glass-backdrop-{pill,card,dock,panel,flare,lens}` as whole `backdrop-filter`
values. Glass components consume those hooks for blur, refraction and dispersion.
The family's surface, backdrop, shadow and rim tiers default to the contract's
material roles (§2.1), so a theme tunes them in `:root` as
`--material-backdrop-panel` and so on; its family block keeps the family's
other tokens. Liquid Glass, Glossy Glass and Frutiger Aero set glass values.

Settings uses separate material tokens for its window, toolbar, sidebar,
grouped cards, dividers, switches and stepper buttons. The Settings, launcher,
notification and quick-settings surfaces share the family's window, card,
control and border tokens. Nocturne, Paper, Tapedeck, Bubblegum and Liquid
Glass provide their own values. Tapedeck uses sharp corners, paired outer
shadows and a raised control gradient for the bevel. Bubblegum uses wider
outlines and offset shadows. Settings requests the design’s 1280 × 880
window size and wraps paired cards into one column at narrow sizes. Tapedeck
uses a compact title bar.

The family's `--glass-radius-round` (999px) rounds circles and pills, and
`--glass-control-text-selected` colours text on `--glass-control-fill-selected`.
Larger fixed radii are module tokens with the Liquid Glass value as their
default: `--date-panel-radius` and `--controls-link-radius` (Glass bar), the
`--dashboard-radius-*` family, `--toast-radius`, and the `--keybind-radius-*`
and `--cheatsheet-radius-*` families of the two shortcut windows. Tapedeck sets
all of them to 0, along with `--radius-full` and `--radius-2xl`, and gives the
dashboard meters solid navy fills.
Settings' navigation and row icon tiles, selection indicator and profile preview
panel read `--glass-radius-nav-tile`, `--glass-radius-row-tile`,
`--glass-radius-indicator` and `--glass-radius-preview-panel` (defaults 7px, 8px,
2px, 3px); Tapedeck squares them and its slider, progress, meter and switch
parts.
The dock, rail, seek thumbs and widget size controls read `--glass-radius-dock`,
`-dock-compact`, `-rail`, `-rail-switcher`, `-app-tile`, `-thumb`, `-thumb-sm`,
`-size-bar`, `-size-chip` and `-size-handle` (defaults 30px, 24px, 37px, 18px,
16px, 9px, 8px, 16px, 13px, 14px). Tapedeck sets them square, and Paper and
Gruvbox Folio set them to 0.

Context menus and dialogs have a vocabulary of their own. `@mesh/overlay-kit`
declares `--overlay-surface`, `-backdrop`, `-text`, `-text-muted`, `-border`,
`-border-width`, `-radius`, `-shadow` and `-font` for the popup, `--overlay-menu-*`
and `--overlay-item-*` for menu rows (height, radius, text size and weight,
hover fill, the focused row's fill and text, the destructive colour),
`--overlay-hint-size`, `--overlay-separator`, `--overlay-dialog-padding` and
`-gap`, `--overlay-title-*`, `--overlay-message-size`, `--overlay-button-*`
(height, radius, fill, hover, text, border, shadow, weight and the primary and
danger pairs), `--overlay-field-*` and `--overlay-error`. Every default is a
contract role, so a theme that sets none still gets a coherent menu and dialog.
Nocturne, Paper, Tapedeck, Bubblegum and Liquid Glass set their own: Paper
draws square hairline slips and prints the focused row in reverse; Tapedeck
uses a brushed-metal faceplate with chrome keys; Bubblegum keeps its thick
outline and hard offset shadow; Liquid Glass uses the panel's glass and
backdrop; Nocturne uses its panel gradient and long shadow.

The islands layout of the Glass bar keeps a compact now-playing control.
Activating its artwork or title expands a music panel with track metadata,
a seek control for known durations and playback controls. The bar exposes
`--island-surface` for the expanded panel.

In Liquid Glass the dashboard uses a nearly opaque outer pane (97–98%) and opaque
reading surfaces for its meters and inbox, so other surfaces do not show through
where the compositor draws no blur. Hyprglass applies extra frost to this pane
when blur is enabled. Its contour threshold on the dashboard and wallpaper
picker excludes the full-screen dimmer. Settings and the inspector use an
opaque gradient and disable their window backdrop through
`--glass-settings-backdrop`. Other themes inherit the panel backdrop tier
for these windows unless they override that token. Reduce
transparency replaces the Settings panel gradient with the opaque color
supplied by `--glass-settings-solid` and masks the glass tier backdrop
filters. Turning it off restores the current glass strength.

The wallpaper module exposes `--wallpaper-base`, `--wallpaper-glow-primary`
and `--wallpaper-glow-secondary`. The three gradients paint when the shell has
no configured backdrop image. The backdrop image takes precedence when set.

### 4.2 Theme tuning and component internals

**Status: shipped.** A theme tunes a module or family with an `@module` block:

```css
@module "@glass/material" {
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
with the candidate theme. When no theme packs are installed, the built-in
theme applies the same part rules. Invalid CSS retains the last-known-good live settings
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

**Shipped:** `mode` is one preference shared by every theme. A theme that does
not declare that mode resolves the mode whose color scheme has that name, then
its default mode, so a light-only theme never makes the selection invalid.

`tokens` is the sparse user override layer of the cascade (§3). An override of a
token family entry (`@glass/material.glass.backdrop.panel`) reaches every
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
keep their existing fields. Large states omit fields in this order, stopping
once the snapshot fits: `tokens` and `provenance`; the host
`system_resources` catalogue; the `themes` catalogue; `available` and `modes`.
If the state still does not fit, only `details` remains inline. An omitted
field means “read details”, not an empty collection. Ordinary host token reads and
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
The revision a published state carries stays readable until the next
`mesh.theme` publication, even when a fact outside the theme moved meanwhile:
a settings commit with no theme effect advances `durable_revision` without
publishing a theme state. Any other revision returns `stale_revision` and the
current descriptor; restart from offset zero. No truncated token is presented
as a complete value.

The shared `@mesh/theme-catalog` reader checks each page against the
requested revision, byte offset and total length. It discards partial data
when the revision changes and reads the new document from byte zero. A
switch back to the same theme starts a fresh request, so replies from the
first visit cannot replace the current list or fire its completion handler.

The shell reuses immutable serialized detail documents after checking their
complete source values, including catalog, resource and settings facts. It
retains at most the published snapshot, the current one when its facts have
moved since, and the latest change, each capped at 8 MiB of serialized source;
larger documents remain readable without retention, from the current facts only.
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

**Shipped stylesheet boundary:** component `<style>` rules are scoped to the
module that declares them. Every component file of a module (its root, its
local components and its extension-point contributions) shares one rule set,
and those rules match only nodes that module's templates authored, including
content its template passes into another component's slot. They never match
nodes authored by a surface host, an imported module or a sibling
contribution, so two modules on one bar may both style `.nav-button` without
either restyling the other's elements. A `prop()` value in a rule therefore
always resolves against an instance of the declaring module: the nearest
enclosing instance that declares that prop. Promoting part of the tree to a
popup keeps each node's scope.

Within one module, rules are shared across its component files and are not
contained by component boundaries or import order: a generic `.pill` in one of
its components restyles a `.pill` in another, and `.pill.battery` offers no
specificity protection against a later matching rule. Prefix internal classes
with the component name, such as `.glass-status-battery`, where two of a
module's components need different looks. A host or theme changes another
module's look only through that module's declared theme hooks (§4), public
parts (§4.4) or props. Theme stylesheets, `@module` blocks and user part rules
are not module-scoped this way; they follow their own scopes above.

**Shipped:** component memo entries retain pre-animation styles. Reuse checks
the theme, rule-index revision, component props, container dimensions, inherited
values and annotated node inputs before skipping a clean subtree. Lifecycle
classes and runtime value overrides remain separate from authored memo inputs.

Component `<style>` blocks support a deliberate selector subset: tag, `.class`,
`#id`, `*`, pseudo-states (`:hover`, `:focus`, `:focus-visible`, `:active`,
`:disabled`, `:checked`, the window states below, …), and compounds of those
(`button.primary:hover`).
A native control's parts are addressed as `host::part` (§6.2).

**Shipped:** component `<style>` blocks also accept the descendant (`.card .label`)
and child (`.list > .item`) combinators, chained (`.a .b > .c`), with a part
allowed on the subject (`.card:hover slider::thumb`). Every compound is scoped to
the declaring module like any other component rule: each side matches only nodes
that module authored. A descendant combinator walks over other modules' nodes
between them, so it reaches slot content and nodes inside the module's local
components. The synthetic wrapper of an embedded component instance is invisible
to both combinators: `.list > .item` matches a local component whose root is
`.item`. A combinator adds no specificity; the rule sits in source order.

Sibling combinators (`a + b`, `a ~ b`) and relational pseudo-classes (`:has()`)
are **not** supported anywhere, and theme stylesheets, `@module` blocks and user
part rules reject every combinator. They are rejected at compile time with a
diagnostic that names the selector.

Combinator matches travel down the tree as an inherited value. The rule index
numbers each distinct left-hand side (at most 128 per surface rule set; a rule
past that never matches and logs a warning), and every node records which of
them its parent and its ancestors match. An ancestor whose match flips (a
`:hover`, a class toggle) changes what its children inherit, so the ordinary
inherited invalidation restyles exactly the dependent descendants on the
targeted and retained paths, and memo reuse compares it with the other
inherited values. A class or state named in any compound of a combinator rule
always re-resolves the node that changed. Rule sets without combinators carry
nothing extra.

### Context rules (`@context`)

**Shipped:** the context set and its inheritance, `@context` in component
`<style>` blocks, `@context` token layers in theme stylesheets, the writers at
the surface root, and the `priority` attribute. **Target:** `context:`
attributes on slots and instances, the script and template `context` read, and
`@context` inside a theme's `@module` blocks.

Every node carries a **context set**: the contract's context keys (§2.1), each
resolved to an ordered value list. A node inherits its parent's set and may
write keys over it; an unwritten tree holds the contract defaults. Today the
only writer is the surface root, which layers, lowest to highest:

1. the contract defaults;
2. the design language: the active theme's manifest `context` (§2);
3. the user: `shell.theme.context` ([08 §1.1](08-settings.md#11-profile-scope));
4. the layout: its composition's `compose.context`
   ([01 §5.2](01-module-system.md#52-composition-modules));
5. the platform: `motion: reduced` while reduced motion is on, and where the
   surface really sits, after layout preferences
   ([08 §1.2](08-settings.md#12-user-layout-preferences)) have placed it:

| Surface | `edge` | `orientation` |
| --- | --- | --- |
| Layer surface anchored top or bottom | `top`, `bottom` | `horizontal` |
| Layer surface anchored left or right | `left`, `right` | `vertical` |
| Layer surface anchored to a corner | `top` for the two top corners, `bottom` for the two bottom corners | `horizontal` |
| Window or lock surface | `none` | `horizontal` |

Scripts and templates read those same placement keys as `surface.edge`
and `surface.orientation` ([01 §3.3](01-module-system.md#33-surface-placement-meshsurface)).
The general inherited context remains a target for scripts.

A component gates rules on the set instead of taking a prop that restates
where it was placed:

```css
.clock { flex-direction: row; }
@context (orientation: vertical) { .clock { flex-direction: column; } }
@context (form: glyph) and (density: compact) { .frame { padding: 0; } }
@container (min-width: 200px) { @context (glyphs: label) { .word { display: flex; } } }
```

- The prelude is one or more `(key: value)` terms joined by `and`. There is no
  `or` and no `not`. A nested `@context` adds its terms to the enclosing one,
  and `@context` nests inside and around `@container`.
- A term matches when its value appears anywhere in the node's list for that
  key, so `(form: compact)` also matches a `glyph` node unless an earlier
  `(form: glyph)` rule says otherwise, and `(content: useful)` matches at
  `useful` and `detail`.
- An unknown key, or a value the key does not list, is a compile error naming
  it. Private keys (`@scope/module.key`) take any value.
- A context rule sits in the cascade where it is written; a matching condition
  adds no specificity.

Sets are interned, so a node's set is one integer in its computed style and in
the inherited values a child resolves against. A node whose set changes
re-resolves, and the change reaches descendants through the same inherited
invalidation as text properties; subtrees whose set is unchanged keep their
styles, and component memo reuse compares the set with the other inherited
values. Nodes built outside a tree (compile-time resolution) take the surface
root's set.

**Token layers.** A theme stylesheet may give tokens other values under a
condition. The block holds `:root` declarations only; any other selector is an
error, as is `@context` inside `@module`.

```css
:root { --spacing-md: 12px; }
@context (density: compact) { :root { --spacing-md: 6px; --control-target-min: 28px; } }
```

Layers satisfied by the surface-root set are folded into the theme's tokens
(§3). A node whose set gives a different outcome, such as a vertical rail under
`@context (orientation: vertical)`, defines the differing tokens as inherited
custom properties, so `var(--spacing-md)` reads the layered value there and
below. A token another token refers to (`--gap: var(--spacing-md)` in the
theme) follows only the fold at the root.

**Priority.** `priority="essential|useful|detail"` on an element names the
content tier it belongs to; untagged elements are `essential`. A node whose
tier is above its set's `content` budget resolves to `display: none`, as a
`hidden` node does: out of layout, paint, hit testing and the semantic tree.
The budget follows `form` and `density` unless a writer sets `content`, so a
`detail` label disappears in a compact bar and returns in an expanded panel
with no rule in the component.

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

These are **ambient**: they describe the surface, so every node in the tree
carries them. `.sidebar:fullscreen` works directly — a nested element does not
need a `.window:fullscreen .sidebar` combinator. A layer surface that was never promoted, and every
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
An absolute child that a negative `right` or `bottom` hangs outside its parent
is the exception: that parent keeps its size on the axis, so the child stays
outside. Its ancestors still cover it.
Overflow-clipping viewports stop those extents on each clipped axis. A
fit-sized viewport keeps its flex and maximum-size constraints. Offscreen
scroll content does not enlarge the viewport, its ancestors or its popup surface.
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
measured content axis takes precedence. A resize that changes which of the
surface's container queries match restyles the tree; any other resize only
lays it out again.

### Pointer targets (`pointer-events`, `cursor`)

**Status: shipped.** `pointer-events: none` removes an element from pointer
hit testing — hover, press, focus-on-press, tooltips and event handlers — so
input reaches whatever it covers. The property is inherited, and a descendant
that sets `pointer-events: auto` is a target again: an overlay can let clicks
through while its edit handles stay interactive. Clipping still applies to the
element's descendants; keyboard focus and semantics are unaffected.

When a surface's component root is `pointer-events: none`, the compositor
input region shrinks to the bounding box of the nodes that are still pointer
targets, from final layout and transforms; with none it is empty. Clicks
elsewhere then reach the windows below rather than a transparent buffer. The
region follows every presented frame. A surface whose root sets this can be
sized for its largest state while a smaller interactive box inside it changes
shape, as a dynamic island does.

`cursor` takes the CSS keywords (`default`, `pointer`, `text`, `move`, `grab`,
`grabbing`, `not-allowed`, the `*-resize` family, `zoom-in`, …) and is
inherited. Over a pointer target, the shell shows the cursor the target or its
nearest ancestor declares; with none, or `auto`, it shows `pointer` over an
element with an activation handler and `default` elsewhere. The shape is sent
with `wp_cursor_shape_v1` when the compositor offers it and drawn from the
cursor theme otherwise. Unknown values are ignored, as in CSS. Hit-tested
popups use their own subtree, so they do not inherit these values from
ancestors outside the popup; the cursor over a promoted popup keeps the
interactive/default choice.

## 6.2 Control parts (`host::part`)

**Status: shipped for `slider`, `progress`, `meter`, `checkbox`, `radio`,
`switch`, scrollbars and inputs.** A native control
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
  Parts inherit text values and custom properties from their host unless a
  theme or component part rule sets them.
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
host's (`switch:checked::track`). A slider's fill and thumb glide to a value
set by a press on the track, a key or a binding write, timed by the
`::fill`'s width transition, else the thumb's `margin` (or `all`) transition,
else `--animation-duration-short`. While the pointer drags, they follow it
exactly, and a drag cuts a running glide short; under reduced motion the value
lands at once. `progress`, `meter`, `checkbox`, `radio` and
`switch` are their own element types, so `input` and `text` rules no longer
match them; select them by their tag.

Part styles are written for a horizontal control. With `orient="vertical"`,
widths and heights, and the start/end and cross-axis margins and padding, swap
automatically, and the fill grows from the bottom.

Not to be confused with `::part(name)` in user stylesheets (§4.4), which
targets parts a module exposes on its own markup.

Scroll containers and inputs have **style-only parts**: they resolve with the
host (so `scroll:hover::thumb` works) but are not nodes and take no layout; the
painter reads their style.

| Host | Parts |
| --- | --- |
| `scroll` (any overflow-scrolling element) | `::track` (the bar; `background`, `border-radius`, border), `::thumb` (the handle; same properties) |
| `input` | `::placeholder` (`color`, `opacity`, `font-style`), `::selection` (`background-color` for the highlight, `color` for the selected text), `::caret` (`color`, `width`) |

`width` on `scroll::track` sets the bar thickness (default 6px; the scroll hit
test follows it) and `width` on `scroll::thumb` a thumb narrower than the track,
centred across it. The inset from the host edge (4px) is core geometry and not
styleable yet. By default (`--scrollbar-gutter: auto`), scrollbars paint as
overlays and consume no layout width; a theme with opaque classic bars (such as
`@xp/theme`) or an individual scroll container may set `--scrollbar-gutter` /
`scrollbar-gutter` to `stable` (reserving `4px` + bar thickness between the
border and padding edge on the bar side of each scrollable axis) or
`stable both-edges` (reserving that gutter symmetrically on both edges). An
explicit `scrollbar-gutter: auto` on a container opts back into overlay bars
even when the active theme sets `--scrollbar-gutter: stable`. The platform stylesheet writes both parts from the scrollbar
tokens below (§2.1), so a theme restyles scrollbars by setting tokens, and adds
`scroll::track` / `scroll::thumb` rules (borders, gradients) for anything more.
With no rule at all the parts reproduce the original look: the track and thumb are the
host's `color` at 20% and 64% alpha with a 3px radius, the placeholder is the
host colour at 60% brightness, the selection at 30% brightness, and the caret is
the host `color`, 2px wide. There is no `caret-color`; use `color` on `::caret`.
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
modules, internal selectors, and `@module` targets that are not installed.
`mesh-shell theme tokens <theme> [--mode <mode>]` prints one installed theme
mode composed as the shell composes it (its `extends` chain, contract
defaults and installed module layers, without user overrides): every resolved
token, element default, rule and keyframe set, one per line and sorted, so two
dumps diff cleanly. The other commands above remain targets.

The theme selector and Settings Appearance cards show counts of tuned modules
and modules using declared defaults, followed by independent modules and
compatibility warnings (internal selectors and absent targets) when the theme
has any. These counts describe additional theme
tuning; modules using defaults still inherit the semantic theme contract. The
selectors show whether the theme follows the shared preference or is pinned to
the active desktop preset. **Keep for this preset** writes a profile preference.
**Make this the shared theme** releases that pin and writes the current theme
to the shared preference. Other pinned presets keep their own themes.
Settings also says what a
theme pick changes, from the theme state's `binding`
([01 §5.2](01-module-system.md)): in a `paired` shell the shell's own bar and
desktop keep their design and the theme styles Settings, menus and popups;
otherwise the theme restyles the whole shell.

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
box inflated by three times the blur radius and any lens displacement reach)
repaints that whole region. The buffer
under the element holds the previous frame's blurred output rather than the raw
backdrop, so a smaller repaint would blur against stale or missing pixels.
If that repaint reaches another blur or filter layer, it also includes that
layer’s input until every affected region is covered. Partial and full repaints
therefore produce identical pixels, and a change inside
a large frosted panel costs a repaint of the panel. Frosted roots over an empty
buffer have no read region and keep small repaints small. The same applies
when solid fills cover the entire sampling area with one color inside the
backdrop root. The compositor region and client-painted rim still apply.
A procedural material can supply a backdrop even when its box is transparent.

Opacity applies once to the element and its descendants. A leaf can apply
opacity directly to a single solid fill or a single background image. Overlapping paints,
filters and blend modes keep their group.

Inside an opacity, blend or foreground-filter group, a descendant reads earlier
content in that group. The blur clamps at the group bounds even on a partial
repaint. Content outside the group cannot supply its backdrop.

An element with its own blur and group opacity samples the parent backdrop
when its descendants use ordinary compositing. The renderer interpolates the
completed group with the original premultiplied pixels, so opacity applies
once to the blur, the element and any children extending beyond its box.

A compositor blurs a region fully or not at all, so compositor blur cannot fade
with its element. An element's region is exported while its opacity, multiplied
by that of its ancestors, is at least 0.5. A closing surface or popup withdraws
its regions at once.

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
momentum, offset clamping, scrollbar interaction, clipping, and promoted-surface
coordinate mapping. Authors choose geometry and can explicitly override axes
and layout through the normal style cascade. One standard wheel notch moves
a scroll area by 28 logical pixels. Fractional notches scale proportionally.
Script scroll handlers retain their axis units. Touchpad, momentum and smooth
wheel offsets land on device pixels; the unrounded position carries between
events, and a scroll that ends at an edge or a wheel target keeps its exact
offset.

A box without width or height paints nothing of its own and takes no pointer or
focus. Descendants outside it still paint and take input, unless its `overflow`
clips them.
A box's opacity, blend mode, mask and filter apply to everything it paints,
including children outside it.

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
In the `animation` shorthand, a bare number is the repeat count. When the value
has no `ms` or `s` time, a bare number above 50, or one followed by another
number, is the duration in milliseconds, so unitless duration tokens work.
A change undone during a transition's delay never moves. While a keyframe
animation is in effect (running, or filling before or after) it overrides
transitions on its properties; during an unfilled delay, after it ends without
`forwards`, or once it is removed, the element shows its own style again and a
transition may animate that change from the value on screen.

**Stagger — shipped.** An animation reads its delay when it starts. Changing
`animation-delay` later neither moves nor restarts it, so a delay computed from
an item's position in a keyed list survives insertion, removal and reordering;
every other timing change starts the animation again. Reduced motion drops
delays with durations, so items appear together at once. Pattern in the
[syntax guide](../frontend/mesh-syntax.md#staggered-lists).

An animation without a duration ends at once, however often it repeats: the
element shows its `forwards` fill, or else its own style, and asks for no
frames. Reduced motion makes every animation one of these, so a looping
animation rests on the element's own style, which should be its static form.
An `animation-iteration-count` of `0` fills with the first frame. A looping
animation whose stops all hold the element's own values asks for no frames
either.

**Show and hide — shipped.** Hiding a surface or popover applies its exit
styles while it stays mapped. Showing it again before it unmaps cancels the
exit: transitions reverse from the pose on screen, and entrance keyframes do
not replay, however quickly the two alternate. They replay only when the
surface opens after it was hidden completely, which also discards every
unfinished animation, so it opens at rest. The root's opacity transition,
delay included, is the longest a hiding surface stays mapped; it unmaps
earlier once nothing is moving. An entrance animation still in effect
overrides the exit transition, so set `animation: none` in the exit style to
fade from its current value.

Animations are sampled before layout, so a layout-affecting value (font size,
border width, keyframes, …) is laid out in the frame that samples it, and a transition that
starts in a frame shows its start value in that frame. Layout positions remain
rounded to whole logical pixels.

**Layout animation — shipped for in-surface boxes and promoted popups; target
for content-measured layer surfaces.** Box geometry (`width`, `height`,
`min-*`, `max-*`, `padding`, `margin`, `gap`, `inset`) does not interpolate
as style. Layout runs once at the final state, and every visible node whose
laid-out rect changed paints a rect that moves from its previous on-screen
rect to the new one; a retarget starts from the rect painted at that moment.
Boxes paint their background, border, shadow, backdrop and clip at the
interpolated size; text, inputs, icons and images keep their final size at the
painted origin, so nothing re-wraps mid-flight. Hit testing, focus, semantics
and input regions use the final layout. One timing covers each change: the
box-geometry `transition` entry of the topmost changed node, otherwise
`--animation-duration-medium` with `--animation-curves-bezier-standard`. An
authored `transition: none` (or `transition-property: none`) on the topmost
changed node lands the change at once.
Nodes that first appear or become shown, frames whose style animation already
moves layout, resets, surface entering and exiting, surface resizes, reduced
motion, windowed list range changes, and geometry a drag moves land at once; a dragged control
part that resizes for its pressed state resizes about its final centre.
A promoted popup keeps its final content size; while it animates, the room the
painted box needs joins its transparent padding, so it is reconfigured once
when the animation starts and once when it ends. The compositor's placement of
its content does not change.

A change that moves no edge by 8 logical pixels lands at once, even with an
authored geometry transition, when the surface has had no input for a second and
no layout animation is running: a meter following a polled value would otherwise
present a run of frames at every poll.

A hovered element stays `:hover` while the pointer is inside its untransformed
layout box and no other element is hit there, so a hover transform that moves
it out from under a resting pointer (a lift or a shrink) cannot toggle hover
every frame. Entering hover still uses the transformed box. Browsers have no
such rule; there a stationary wrapper's `:hover` drives the moving child
(`.wrap:hover .card`), which MESH also accepts.

#### Transform origin of a moved popup

**Status: shipped.** A promoted popover's authored `transform-origin` is for the
placement its `anchor`, `gravity` and offsets ask for. When the compositor
flips or slides the popup by a distance, the used origin moves the opposite way
by the same distance on that axis, but no further out of the box than the
authored origin was (not past an edge when it was inside). It stays where the
trigger is: `50% 0%` below a trigger becomes `50% 100%` when the popup flips
above it. The default origin, `50% 50%`, names no side and stays. Paint, hit
testing and the paint reserve use the same origin. The placement is known before
the popup's first frame is presented, so the entrance starts from the right
side. Content already painted for another placement is painted again first,
which can wait for the parent surface's next frame.

#### Opening from the trigger

**Status: shipped.** A layer surface the user opens, and every promoted
popover, grows out of the element that opened it and shrinks back into it when
it closes, however it is closed. The core scales and fades the finished panel
about the middle of that element; layout, focus, semantics and hit targets are
final from the first frame. Modules author nothing for this, and their own
`transform`, `opacity` and lifecycle styles apply inside it.

- A surface's trigger is the control the user pressed or activated by key. A
  shortcut or command names no control, so the surface uses the last control
  that opened it. A surface that neither the user nor a remembered control
  opened (a notification, an OSD) has only its authored styles. A popover's
  trigger is its `anchor-ref`.
- When a surface fills the output, the boxes inside it that do not are the
  panels that move. Backdrops behind them fade in place.
- Opening takes `--animation-duration-long` with
  `--animation-curves-bezier-standard`; closing takes 60 % of that. Closing a
  panel that is still opening turns it back from where it is.
- Reduced motion, floating windows, the lock screen, tooltips, a trigger on
  another output and profile switches skip it.

At runtime revision 3, `data-motion-key="art"` on two mutually exclusive
elements links their painted boxes across a structural replacement. Use
a unique key (1–128 bytes) per surface, including a stable item ID when
repeating a component. An activated button can also share the key with a
destination on the layer surface it opens on the same output. The destination
scales and translates from the source rectangle. Its layout, focus and input
use the final rect throughout. A reversal starts at the last sampled pose.
Only outermost visible participants match. Duplicate keys, unavailable
origins and promoted popups fall back to ordinary motion. The destination
remains clipped to its surface. Reduced motion skips the transition.

`open-origin: none` on the root of a surface or on a `<popover>` turns it off,
for a panel with a motion of its own. The default is `open-origin: trigger`.

## 11. Liquid glass (`backdrop-filter: refract()`)

**Shipped.** A refracting pane can sample pixels MESH painted earlier in
the same surface. Background-layer wallpaper surfaces can sample the
configured wallpaper image, and so can a higher layer surface that reserves
its own extent while the compositor reports the MESH wallpaper as the only
thing beneath it. Refraction of other clients' content still requires a
compositor effect.

| Surface layer | Source for a refracting element |
| --- | --- |
| `background` (wallpaper) | The configured `shell.render.backdrop.image`, cover-fit to the output and sampled at the surface origin. |
| `bottom`, or `top`/`overlay` reserving its extent, over the MESH wallpaper | The same image at the surface's compositor-reported origin, plus earlier MESH content. See *Reserved layers*. |
| Other `bottom`, `top`, `overlay` surfaces and promoted popups | Earlier MESH content inside the current backdrop root. The compositor supplies supported blur of the desktop beneath the surface. |

**Reserved layers.** A higher-layer surface samples the wallpaper only while
every condition holds; otherwise it keeps compositor blur and the lit rim, and
switching repaints the surface once.

- The active `mesh.surface-geometry` provider reports the surface's rectangle,
  and each layer's level and stacking position on the output. Predicted
  placement never qualifies.
- A `top` or `overlay` surface is anchored to an edge and its exclusive zone
  covers its margin plus its extent there, so no tiled window enters the
  rectangle. Windows never go under a `bottom` surface, which needs no zone.
- The frontmost layer behind the surface's glass extent, below the windows,
  is a visible MESH background surface that covers it, whose own paint there
  is an opaque, unclipped `refract(0px 0px)` pane with nothing painted over
  it. The glass extent is the union of the surface's `backdrop-filter` panes,
  each grown by its blur and refraction reach; the surface's transparent rest
  may overlap other layers, such as a one-pixel idle inhibitor in a screen
  corner. Layers that surface hides, such as another shell's wallpaper, do not
  matter.
- The provider does not report `compositor_refraction`. A compositor that
  refracts the real desktop, windows included, is preferred.

Wallpaper-sampling panes with a bezel also raise the sample's saturation
(×1.5) and brightness (×1.08), then compress its highlights: luminance above
0.42 rises at 35% of its source rate, so glass over a light sky reads as tinted
glass and keeps light text legible, while dark content is unchanged.
`saturate()` and `brightness()` replace those two defaults; the highlight
compression stays.

A floating window moved under such a surface, or one sliding beneath it during
a workspace animation, is not seen: the pane shows the wallpaper there.

The local lens blurs its input before displacing it. Dispersion samples red
and blue at their own offsets and preserves alpha from the central sample.
The rim and grain paint over the result. A pane with no earlier content in
its read region skips local sampling. Damage to a live input repaints the
region reached by both the displacement and the blur kernel. Refraction
within an opacity group follows the backdrop isolation rules in §10.

Plain wallpaper draws can sample the decoded image directly when the source
fits the output's pixel budget and the draw aligns with the output pixel grid.
The output still uses the same centered cover fit. A wallpaper-backed lens
reads its prepared image, so ordinary repaint damage stays local. Prepared
images are cached per output size and blur radius; radii below 4 device pixels
round to half pixels. Once the shell is idle it releases the decoded source
unless a draw samples it directly, and decodes the file again for a prepared
image it has not cached. A repaint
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
it: its materials export blur regions, fills keep an even alpha above the
contour threshold and shadows stay below it. While the geometry provider
reports `compositor_refraction`, MESH paints no rim or wallpaper refraction on
higher layers, so the plugin's edge is the only one. Without the plugin the
same theme falls back to compositor blur, and its reserved layers sample the
wallpaper. While the plugin is loaded the Hyprland geometry provider reports
`compositor_refraction` and MESH leaves those layers to it.

**Shipped:** a theme states whether the plugin should draw behind MESH
surfaces with `recommends.compositor_glass` (`true` for `liquid-glass`, `false`
for the solid Material-style themes). `mesh.theme` publishes the active value as
`compositor_glass`; `@glass/bar` forwards it to `mesh.wm.set_glass_enabled`,
which the Hyprland backend applies by toggling hyprglass's layer glass. A theme
that omits it leaves the compositor as configured. The plugin itself, its
`mesh` presets and the layer list belong to the `glass` part of
`@mesh/hyprland-config`, which loads and unloads it; the `@glass/desktop`
composition depends on that provider and turns the part on. `mesh.wm` glass
requests only feed that definition and do nothing while the part is off
([compositor guide](../guides/compositor-integration.md#liquid-glass-hyprglass)).
`mesh.theme.set_backdrop_image { path }` (`service.theme.control`) selects an
absolute image file, writing where the other appearance settings go, and
repaints every surface. Reapplying the setting after replacing the file at the
same path refreshes the wallpaper and its prepared lens images. The
`mesh.theme` state publishes the configured path as `backdrop_image`.
Since 1.1, `backdrop_ready` indicates that the renderer installed that
image. A missing or undecodable file leaves the path intact and publishes
`false`. Wallpaper surfaces show their theme background until a successful
load, even when the file is replaced at the same path. On a 1.0 provider
the readiness field is absent and modules fall back to checking the path.

```css
.card {
    backdrop-filter: blur(6px) refract(40px 30px) dispersion(4px) grain(0.06);
}
```

| Function | Meaning |
| --- | --- |
| `blur(<px>)` | Blur of the sampled source. |
| `refract(<depth> [<edge>] [squircle \| circle])` | A convex glass slab `depth` pixels thick with an `edge`-wide bezel (default `depth`). Inside the bezel the sample point is where a vertical ray, refracted at index 1.5 by the bezel's slope, reaches the back face; the centre stays undistorted. The bezel's height is `h(u) = (1 − (1 − u)^k)^(1/k)` across its width `u`: `squircle` (the default, k = 4) is flat almost to the outline, so content bends in a narrow band at the rim; `circle` (k = 2) is a quarter circle, like the edge of a liquid drop, so content bends and magnifies across the whole bezel, and its lighting keeps the specular line and sheen without the point glints. `refract(0px 0px)` paints the source unrefracted. |
| `dispersion(<px>)` | Red/blue channel separation proportional to the refraction displacement (about 3% per pixel), so fringing is strongest at the bezel and absent in the centre. The fraction is per authored pixel of dispersion and stays constant across output scales. |
| `reflection(<amount>)` | 0 to 1. Over a sampled backdrop, the bezel mirrors what lies just outside the pane: each bezel pixel blends in, lightened, the point reflected across the outline, up to 90% of `amount` at the outline, fading to nothing where the top is flat. It also multiplies the specular line by `1 + 2.5 × amount` and adds a broad reflected highlight over the steep bezel, the only part applied over compositor blur. Over a sampled backdrop, a reflecting pane's highlights also take the hue of what they light (normalised to a full brightest channel, blended halfway at `amount` 1), and its bezel samples average four rotated-grid taps spread over a footprint of 1 to 4 px that grows with the displacement, so compressed content does not alias into streaks. Reading past the outline extends the pane's reach to twice the bezel width plus 4 px. |
| `saturate(<amount>)` | Saturation of what the pane shows behind it, around Rec. 709 luma: 1 leaves it unchanged, 0 is greyscale. A number or a percentage, clamped to 0–8; a negative amount rejects the declaration. It applies to the wallpaper sample, to the in-surface blur and to the in-surface lens on CPU and GPU, before refraction. Undeclared, a wallpaper-sampling pane with a bezel uses 1.5 and every other pane 1. |
| `brightness(<amount>)` | Gain on what the pane shows behind it, with the same syntax, range and paths; on a wallpaper-sampling pane with a bezel it applies before highlight compression. Undeclared, such a pane uses 1.08 and every other pane 1. |
| `grain(<opacity>)` | Stable device-pixel noise over the backdrop. The repeating 256×256 pattern stays aligned to the surface pixel grid when the element moves, scales or rotates on CPU and GPU. Opacity is clamped to 0–1. Zero disables it. Grain without a bezel adds no edge highlight. |

`saturate()` and `brightness()` tone a pane that also blurs, refracts or adds
grain; alone they paint nothing. A transition between a declared amount and an
undeclared one switches at its start.

On a source-sampling surface, an element with `refract()` is painted
client-side under its own background and border (`ApplyBackdropRefraction`)
and is never exported as a compositor blur region. Elsewhere the rim highlight and grain (`ApplyBackdropRim`) paint over
the locally filtered pixels, under the element's own background. Without a backdrop source, a source-sampling element
paints only its own background.

**Lighting.** A non-zero `edge` lights the bezel as glass seen from straight
above, from the same surface slope that bends the sample. A key light comes
from the upper left. A specular line about 1.5 device pixels wide runs along
the outline: at 12% where the rim is side-on to the light, rising with the
fourth power of how directly the rim faces the key light, and to 60% of that on
the side facing away, where the light reflects through the slab. The two
corners on the light's axis therefore glint, joined by dimmer sides. On a
`squircle` bezel, Blinn-Phong glints from the key and its reflection sit a few
pixels inside the edges facing them; a `circle` bezel has none. Schlick reflectance (F0 = 0.04) adds an inner sheen over the steep part
of the bezel, strongest on the same two sides. The edge facing away is shaded
by up to 12%. The flat interior is unlit. `ApplyBackdropRim` applies the same
model over compositor-blurred pixels, treating a band as wide as `edge` (1.5
to 16 device pixels) with the pane's profile as the bezel.

**Placement.** When an active `mesh.surface-geometry` provider identifies a
background surface by its output connector, layer namespace and client PID, the
shell samples at its reported output-local origin. This includes space reserved
by other clients. If the record is missing or ambiguous, the shell predicts the
origin of a background surface from the surface anchor, margins and exclusive zones of higher MESH
layers on the same edge and active output. Surfaces awaiting output placement
contribute no zone. A change to the sampling origin or output dimensions
repaints an idle wallpaper surface.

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
or percentage coordinates. A color interpolation method (`in oklch longer
hue`) may precede or follow the direction or shape
([§12.5](#125-color-interpolation-color-interpolation-method)). Still outside this profile: repeating gradients,
`conic-gradient`, length stop positions, explicit radial radii, and multiple
background layers.

`background-size` and `background-repeat` lay out the image or gradient as in
CSS. `background-size` takes `cover`, `contain`, or one or two of a length, a
percentage of the box, or `auto` (one value sets the width and leaves the
height `auto`). The initial `auto auto` draws an image at its own size — its
pixels count as logical pixels — and a gradient over the whole box; one `auto`
keeps an image's aspect ratio and, for a gradient, takes the box's extent.
`background-repeat` takes `repeat-x`, `repeat-y`, or one or two of `repeat`
(the initial value), `no-repeat`, `space` (whole tiles with the leftover
space shared between them; one tile when fewer than two fit) and `round`
(tiles resized so a whole number fills the box, keeping the ratio when the
other size is `auto`). Tiles start at the box's top-left corner: MESH has no
`background-position`, `background-origin` or `background-clip`, and the
background box is the border box. Tiles are clipped to the box and its
rounded corners. The `background` shorthand resets both properties to their
initial values and does not accept them; set them with the longhands after
it. Invalid values are ignored. A background whose single tile covers the
box paints exactly as an untiled one; other tiles are recorded once and
repeated through a picture shader, so a tile with a fractional device size
is resampled.

```css
.dots {
  background-image: radial-gradient(circle, var(--color-outline) 30%, transparent 35%);
  background-size: 8px 8px;
}
.wallpaper {
  background-image: url("ribbon.jpg");
  background-size: cover;
  background-repeat: no-repeat;
}
```

`box-shadow` accepts comma-separated shadows in logical pixels.
Each shadow has two offsets, optional blur and spread lengths (`px` or unitless),
and an optional theme-compatible CSS color or `currentColor` before or after
the lengths. As in CSS, an omitted color is `currentColor`; negative blur
is clamped to zero. `none` clears the entire list. Malformed lists clear the
shadow value rather than painting a valid prefix. Outer shadows paint behind
the box. On rectangular and rounded boxes, `inset` shadows paint above the
background and below content, clipped to the inner border edge. A positive
spread narrows the clear area. A positive horizontal offset shades the left
edge. Within each group the first layer paints on top. Additional shadow layers
are not interpolated by the existing single-shadow animation contract.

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

**Shipped:** `currentColor` is accepted wherever a color is: `color`,
`background`/`background-color`, gradient stops, the border color properties
and shorthands, `outline`/`outline-color`, and every `box-shadow` and
`text-shadow` layer, written directly or through `var()` of a local custom
property or theme token. Like CSS, it resolves against the `color` of the
element that *uses* it, not of the element or theme that defines the
variable, and it keeps following that color through inheritance, restyles
(such as a parent's `:hover`) and `color` transitions and keyframes. In
`color` itself it means the inherited color, like `color: inherit`; both
override an earlier rule's color. A surface root has no parent, so there
both leave the color unchanged. `currentColor` inside a color
function such as `color-mix()` is not supported.

**Shipped:** `text-shadow` accepts `none` or comma-separated shadows, each
two offsets, an optional non-negative blur radius (`px` or unitless) and an
optional color before or after the lengths. The color may be a literal, a
`var()` of a local custom property or theme token, or `currentColor`; an
omitted color is `currentColor`, which follows the element's own `color`
even when the shadow is inherited. Malformed lists clear the value. Like CSS,
the property inherits. A `text` element paints each layer as a blurred,
recoloured copy of its glyphs beneath them, first layer on top, past the
element box and clipped only by its ancestors; damage bounds and retained paint
signatures include every layer. A `text-shadow` transition or keyframe
interpolates the first layer only. Inputs, tooltips and key hints do not paint
text shadows.

```css
.title {
  color: var(--color-on-surface);
  text-shadow: 0 1px 2px rgba(0, 0, 0, 0.6), 0 0 8px var(--color-primary);
}
```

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

**Scroll margin.** `scroll-margin` (one to four lengths, as `margin`) and its
`scroll-margin-top|right|bottom|left` longhands grow the area that scrolling an
element into view keeps inside its scroll containers: keyboard focus moves,
managed-popup navigation and `refs.x:scroll_into_view()`. Each side keeps at
least the element's drawn outline extent (`outline-width` + `outline-offset`),
so a focus ring is not clipped at the viewport edge; transforms apply as for
the box itself. It never affects layout or paint.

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

Each border side has its own color: `border-color` takes one to four colors
in `top right bottom left` order, `border-<side>-color` sets one side, and a
`border-<side>` shorthand sets only its side's width and color. Sides with
different colors meet along the mitre line from the outer corner through the
padding-box corner; a rounded corner is split along the same line. A side
with zero width or a transparent color draws nothing. Border color
transitions and keyframes interpolate each side separately.

A scooped corner clips the element's own painting: background, gradient,
border and `backdrop-filter`. The border follows the scoop's inward arc, with
the mean width of the two edges that meet there and the color of the wider
one. A refracting wallpaper pane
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
output size are bounded. The size limit counts the visible part of the box and
allows one 8K output (7680×4320 device pixels). Invalid or over-budget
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

**Shipped:** a component can share a dedicated render target from its primary
surface with one of its promoted child surfaces. Give the target a
`shared:`-prefixed name and set `render-export="true"`. A material in the
child uses the same full name. Both nodes must belong to the same component
instance. The primary surface supplies only its explicit target pictures.
A child cannot sample another root, its siblings or the surface framebuffer.
A local declaration takes precedence, including a rejected local declaration.
Changing or withdrawing an export invalidates subscribed children. A picture
that reads a live frame cannot be exported across surfaces.

```xml
<box render-target="120 80" render-source="shared:swatch" render-export="true">
  <box class="swatch" />
</box>
<!-- Inside a promoted child surface of this component -->
<box material={shade} material-source="shared:swatch" />
```

**Shipped:** `material-source={frameHandle}` samples a [live frame](../modules/backend-events.md#live-frames)
stretched to the material box. A replacement or retirement wakes the paint
consumer. Every lookup checks the current audience before consulting cached
pixels. A portal capture is restricted to the requesting primary surface,
including when a child has the same handle. An unavailable or unauthorized
frame uses the ordinary missing-source fallback.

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

## 12.4 Alpha masks (`mask-image`, `scroll-fade`)

**Shipped:** `mask-image` takes `none` or a single linear or radial gradient
with at least two stops. Linear masks accept a direction or angle.
Radial masks use the same circle or ellipse, extent and `at` position as a
radial background. Lengths along an ellipse resolve against its horizontal
radius. For example, `radial-gradient(circle at center, black 24px, transparent 24px)`
clips the painted group to a 24px circle without changing pointer targets.
A stop's position may be a
percentage, a `px` length, or `calc(<percentage> ± <length>)`; lengths resolve
against the gradient line when the element paints, so a fixed-width fade keeps
its width at any box size:

```css
.page-scroll {
  mask-image: linear-gradient(to bottom, transparent, black 24px,
                              black calc(100% - 24px), transparent);
}
```

Only each stop's alpha masks. The element and its descendants composite as
one group (like `opacity`), the group is multiplied by the mask over the
element's border box, and paint outside the border box is masked out, as with
CSS `mask-clip: border-box`. Opacity and blend mode apply to the masked group,
and a `filter` or in-surface backdrop blur inside it is masked with the rest
of its pixels. A compositor blur region (§10) requested inside a masked
element is not masked: the compositor blurs its whole rectangle. A masked
element's own `backdrop-filter` does not share the group's backdrop copy.
Image masks, multiple mask layers and the `mask-size`,
`mask-repeat`, `mask-position` and `mask-mode` longhands are not supported; an
unsupported value is a style diagnostic and leaves the element unmasked.

`scroll-fade: none | <length>` is a MESH property for scroll containers. It
fades an edge only while content is scrolled past it: the fade at each edge
grows with the scroll distance to that end, up to the given length, so a page
at rest at the top has a sharp top edge and a faded bottom edge. It applies to
both scroll axes, multiplies with `mask-image`, and masks nothing while the
element has nothing to scroll. Either property keeps the mask fixed to the
viewport while content scrolls beneath it; a masked element inside scrolled
content moves with the content. Scrolling a masked scroll container still
shifts its retained pixels in place where the mask is fully opaque and replays
only the partial bands, provided its mask is a `scroll-fade`, an axis-aligned
`mask-image` whose opaque part is one span, or both; other masks repaint the
viewport. Axis-aligned masks sample one alpha per device row or column, so a
repainted band matches a full paint exactly. Both properties are paint-only
and do not animate. The CPU and GPU painters apply them identically.

## 12.5 Color interpolation (`color-interpolation-method`)

**Status: shipped.** A color between two others depends on the space they are
mixed in. The method is one of:

| Method | Mixes |
| --- | --- |
| `auto` (initial) | sRGB channels and alpha separately, without premultiplying |
| `in srgb` | sRGB, premultiplied |
| `in oklab` | OKLab, premultiplied: even perceived steps, straight line |
| `in oklch [shorter\|longer\|increasing\|decreasing hue]` | OKLCH, lightness and chroma premultiplied: keeps chroma while the hue turns; `shorter hue` is the default |

- **Gradients** take the method in their own syntax:
  `linear-gradient(in oklch longer hue, red, blue)`,
  `linear-gradient(to right in oklab, …)`, `radial-gradient(circle in oklab, …)`.
- **Transitions and keyframes** take it from the
  `color-interpolation-method` property of the animating element's target
  style. It applies to background, border, text, first box-shadow and first
  text-shadow colors. It does not inherit, does not animate, and is not
  allowed inside a keyframe stop. An interrupted transition chooses its hue
  direction again, from the color on screen.

Rules, following CSS Color 4:

- **Alpha.** Every explicit method premultiplies, so a fade to `transparent`
  keeps its color. With `auto` it darkens toward the transparent end's own
  channels, as before.
- **Hue.** A gray end (equal sRGB channels, which includes `transparent`) has
  no hue of its own and takes the other end's. `longer hue` between two equal hues makes
  a full turn; a gray end makes none.
- **Gamut.** The result is always an 8-bit sRGB color. A mix outside sRGB
  keeps its lightness and hue and loses chroma until clipping the rest is not
  noticeable (0.02 in OKLab). No method gives wide-gamut output.

A gradient with an explicit method is painted as at least 16 sRGB segments per
stop interval, and one per 10° of hue; the painters are unaware of it.
`mask-image` gradients take no method.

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
  box-shadow: 2px 2px 0 var(--color-shadow);
  backdrop-filter: blur(1px) refract(8px 8px circle);
  padding: 5px 8px;            /* one value, or vertical horizontal */
  font-family: var(--typography-family);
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

`background-color`, `background-image`, `border-color` and `border-width` are
accepted as longhands. `background` and `background-image` also take a
two-stop top-to-bottom `linear-gradient()`, painted over the background
colour. Colours the rule omits follow `--color-surface-container`
(background), `--color-surface-container-high` (border) and
`--color-on-surface` (text). The text uses the first `font-family`, else the
active UI font family, at line height 1.3. The border is drawn outside the
box, and `border-radius` rounds its outer edge, so a square tooltip keeps
square corners at any border width.

`box-shadow` takes up to four layers, with outer shadows around the bordered
box and `inset` shadows inside the border. `backdrop-filter` takes the element
syntax (§11). Blur and grain apply to MESH content already painted beneath the tooltip, and a
`refract()` bezel paints the glass rim over it, except under compositor glass.
When the filter blurs, the settled tooltip also exports a compositor blur
region, in place or as a promoted popup, so the desktop beneath is frosted;
the region is withheld while the enter animation runs, because it cannot grow
or fade with the box. Key hints use the same chrome as small key caps.

Metrics are clamped to the surface's tooltip overlay reserve: `max-width` to
320px, `padding` to 12px, `border-width` to 4px, and each shadow's offsets to
8px, blur to 8px and spread to 4px. The `animation` names a theme `@keyframes`
rule whose stops may declare `opacity` and `transform` (`scale()`,
`translate*()`).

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
output edge is in the way, slides along it, and accepts no pointer input.
Its window geometry includes up to 8 logical pixels of the paint reserve on
each side to keep text away from output edges. Configure replies and later
commits use that same geometry so the tooltip keeps its original scale.
A bottom dock's tooltip therefore shows above its icons with either anchor.
Cursor placement always paints in place.

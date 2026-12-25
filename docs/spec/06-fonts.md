# 06 — Fonts

> Part of the [MESH Specification](README.md).

The font system is deliberately the icon system's twin: semantic **roles**
instead of logical icon names, **font-pack modules** instead of icon packs,
same chain/override/settings idioms. One mental model, two resources. MESH
ships no fonts; fontconfig is the authority for what is installed.

**Status: partially shipped** — MESH enumerates every system font through
fontdb/fontconfig, exposes the catalog to settings, and applies the selected
exact family live through the shell typography tokens. Font-pack role mapping,
pack-qualified references, per-module chains, and direct `font-family` aliases
for module overrides are shipped. Fallback chains per script are deferred.

**Shipped catalog transport:** `mesh.theme.system_resources` includes the first
24 `font_families`, `font_total`, and an opaque `font_revision`. Read-authorized
clients request more with `mesh.theme.list_font_families(offset, limit)`
(`theme.read`); the limit is clamped to 1–24. The completed call returns
`families`, `total`, `next_offset` (null at the end), and `revision`. Offsets
beyond the catalog return an empty final page. Clients discard pages whose
revision differs from their initial page. Settings loads pages on “Show more”
instead of receiving every installed font in each theme update.

## 1. Three layers

```
System font              Font-pack module             Theme / frontend
(fontconfig)             (mapping only)               (logical roles)

Inter, JetBrains Mono →  @mesh/fonts-default        → font-family: var(--font-body)
                         maps body → Inter,
                              mono → JetBrains Mono
```

## 2. Logical roles

Material-3-style role vocabulary; packs and themes may add roles but should
prefer the standard set:

| Role | Use |
| ---- | --- |
| `display` | Hero / large headings |
| `headline` | Section headings |
| `title` | Card / dialog titles |
| `body` | Default running text |
| `label` | UI labels, form fields |
| `caption` | Secondary / fine print |
| `mono` | Code, fixed-width |

## 3. Consumption — roles are theme tokens

Roles surface to styles as **`--font-<role>` theme tokens** (composed into
the theme cascade, [04 §3](04-styling.md)), so components consume fonts the
same way they consume every other design value:

```css
.title  { font-family: var(--font-title); }
.term   { font-family: var(--font-mono); }
.brand  { font-family: "inter/display"; }   /* pack-qualified escape hatch */
```

- A `font-family` value containing `/` is a pack-qualified reference
  (`<pack-id>/<role>`), bypassing the chain — use sparingly.
- A value matching an installed family name verbatim (`font-family: Inter`)
  selects that family ahead of role lookup in the pack chain.

### 3.1 Metrics, measures and spacing

**Status: shipped.** Measuring and painting shape text with one set of
inputs, so everything below changes both alike.

| Style | Accepts | Meaning |
| --- | --- | --- |
| `width`, `height`, `min-*`, `max-*` | `em`, `ch`, `ex` | `ch` is the advance of the font's `0`, `ex` the height of its `x`, `em` the font size. |
| `letter-spacing` | px, `em`, `ch`, `ex`, `normal` | Added after every character, the last one included. Children inherit the resolved length, as in CSS. |
| `line-height` | a number | Line distance as a multiple of `font-size`, never less than 1. A unit is ignored: `20px` means 20 times. |
| `font-size-adjust` | `none`, a number | Draws text at the size whose x-height is that share of `font-size`; inherited. The line distance stays that of the authored size, down to one adjusted font size. |
| `font-feature-settings`, `font-features` | OpenType tags | `"kern" 0` turns kerning off, `"tnum"` gives digits one width. A font without a feature ignores it. |

```css
.prose   { max-width: 60ch; line-height: 1.5; }
.counter { font-feature-settings: "tnum"; }
.caps    { text-transform: uppercase; letter-spacing: 0.08em; }
```

- **Readable text.** Keep running text to 45–75 `ch`. A `ch` width is rounded
  up to a whole pixel, so `20ch` of a monospace font holds 20 characters. In a
  proportional font `0` is usually wider than the average letter, so a line
  holds more characters than its `ch` count.
- **Kerning is on by default**; no style is needed for it.
- **Metrics come from the face the text is drawn with**, after aliases and
  fallback, and follow the interface and text scale. A font without a stored
  x-height is measured from its `x`; one without either glyph counts half the
  font size for `ch` and `ex`. A changed font restyles the surface.
- **Baselines.** `align-items` aligns boxes; there is no baseline value. Texts
  of different sizes, and icons that are not symmetric, need an authored offset.

`em` also works in `gap`. Padding, margins and `flex-basis` take px only.

## 4. Font-pack module shape

```json
{
  "name": "@mesh/fonts-default",
  "version": "1.0.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "font-pack",
    "font_pack": {
      "id": "default",
      "requires": {
        "fonts": [
          { "family": "Inter", "version": ">=4.0" },
          { "family": "JetBrains Mono", "version": ">=2.0" }
        ]
      },
      "mappings": {
        "display": "Inter", "headline": "Inter", "title": "Inter",
        "body": "Inter", "label": "Inter", "caption": "Inter",
        "mono": "JetBrains Mono"
      }
    }
  }
}
```

- `id` — short alias for pack-qualified syntax.
- `requires.fonts` — expected fontconfig families; soft (warn, never block).
- `mappings` — flat role → exact fontconfig family name. No in-pack fallback
  chains; cross-pack fallback is the chain.
- A pack may additionally bundle-register font *files* it ships in-module
  with the text renderer at load (the one case where a pack carries assets,
  for shells on minimal systems). Files register into cosmic-text; they are
  not installed system-wide.

Consumers (themes, frontends) declare packs via
`mesh.uses.resources.fonts: ["@mesh/fonts-default", …]` — same bucket rules
as icons ([05 §3](05-icons.md)).

## 5. User configuration

Via the settings store ([08](08-settings.md)):

```json
{
  "shell": { "fonts": { "packs": ["@mesh/fonts-default"], "ui_family": "Inter" } },
  "@mesh/navigation-bar": {
    "fonts": { "use_packs": ["@mesh/fonts-compact"],
               "overrides": { "label": "default/caption" } }
  }
}
```

`shell.fonts.packs` prepends to every consumer's chain; `use_packs` replaces
per module; `overrides` is the per-role user knob. `ui_family` is the shipped
v1 "default UI font" setting and names an exact installed family. Selecting a
theme sets `ui_family` to the first installed family the theme recommends
([04 §2.2](04-styling.md#22-recommended-fonts-and-icons)).

## 6. Resolution order

For a `font-family` value `X` in module `<id>`:

1. User per-module override (`<id>.fonts.overrides.X`)
2. Author override (manifest `mesh.fonts.overrides.X`)
3. Pack-qualified (`pack/role`)
4. Verbatim installed family name
5. Effective chain (user shell packs + declared chain / `use_packs`)
6. System default sans-serif via fontconfig (one warning per `(module, role)`)

## 7. Rendering & caching

The binding layer hands the text renderer the surface module's alias map for
direct `font-family` values. For example, `font-family: editorial` resolves
through the user and author overrides even when `editorial` appears solely in
those overrides. Alias maps are cached per module and rebuilt on font
registry revisions. Cosmic-text and swash load, shape and rasterize the
resolved fonts and handle glyph fallback.

**Shipped:** a `font-weight` a static family has no face for takes that
family's nearest face, in CSS Fonts weight-matching order (600 takes 700 before
400). A variable family keeps the requested weight.

## 8. Deferred

Per-script font stacks, role-level fallback chains inside packs, weight/width
sub-role mapping, and hard version gating are all deferred until the minimal
model proves out. RTL/bidi and missing-script fallback remain renderer
responsibilities ([07 §7](07-i18n.md)).

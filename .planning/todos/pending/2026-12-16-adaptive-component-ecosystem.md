# Adaptive component ecosystem: one widget, any shell, any design language

**Status:** design, 2026-12-16. Nothing implemented. No module, config, spec or
code was changed. This note needs a backlog line linking to it before it counts
as open work (the no-orphans rule).

**Builds on:** [module system rethink](2026-12-16-module-system-rethink.md)
(bundles, reuse ladder, domain modules, models, host presets) and
[authoring ergonomics](2026-12-16-authoring-ergonomics.md). Where this note
changes one of the rethink's steps it says so. Landed since the rethink and
assumed here: theme `extends`, token contract 1.2 (material and window groups),
`themeBinding: paired | recommended`, `computed()`, `task.every`, contract
defaults, module-scoped component styles, `doctor --grain`, `doctor --contracts`.

**The owner's goal, restated.** Every module is downloadable and usable in any
shell. A theme change restyles it. When a theme change is not enough, the extra
work needed to make it fit must be small, must be done in the right place, and
must not turn into a private copy that stops receiving updates.

---

## 0. Short answer

The problem is an N × M problem: N components times M design languages. Every
system that lets either side reach freely into the other (GTK3 themes, GNOME
Shell extensions, Skyrim compatibility patches) pays N × M in breakage. Every
system that forbids it (libadwaita, VS Code colour themes) pays in sameness.
The systems that got out of the trap did it the same way: they put a small,
shared, versioned vocabulary between the two sides, gave every entry a default,
and let each side talk only to the vocabulary. Then the cost is N + M.

MESH already has that vocabulary for **scalar values** (the token contract) and
for **services** (interfaces and providers). It has nothing for the two things
that make a widget look foreign in a shell:

1. **Categorical choices**: is this a vertical rail, a compact cell or an
   expanded card; does this design language use pictograms or text labels.
2. **Idioms**: what a "level", a "readout", a "status indicator" or a "selector"
   looks like. Tapedeck draws a level as a VU needle, Amber CRT as box-drawing
   cells, Glass as a pill slider, a tiling bar as `vol 40%`. No token expresses
   that, so today each shell rewrites the widget (50 single-shell UI modules
   hold 67% of UI lines; `doctor --grain`, 2026-12-16).

The design adds one interlingua for each, built from machinery MESH already
ships:

| Gap | Mechanism | Built from | Cost model |
| --- | --- | --- | --- |
| Categorical choices | **Context**: typed, inherited, enumerated values with ordered fallback, read in CSS with `@context` | ambient pseudo-states, `@container` gating, inherited custom properties | resolved at theme/mount time, never per frame |
| Idioms | **Patterns and skins**: a pattern is a presentation contract; a skin implements it. *interface : provider :: pattern : skin* | interface modules, contract versions, provider selection, component imports | resolved at theme compose; one table lookup at mount |

Everything else in this note supports those two: a design language as a
first-class thing separate from the palette, a fit report computed from the
compiler's own knowledge so compatibility is visible before download, overrides
that are anchored on declared names so they survive updates, and
representations that morph for an island shell.

The preliminary proposal (enumerated "style hints" such as
`ornament: none|outlined|glass|retro` that components branch on) is **rejected
in that form** and transformed; §3.1 says why.

---

## 1. The tensions

| Tension | Failure when the author side wins | Failure when the theme/user side wins |
| --- | --- | --- |
| **Author intent vs theme intent** | libadwaita: one look; users feel locked out | GTK3: themes broke apps; authors got the bug reports ("please don't theme our apps", 2019) |
| **Visual vs structural change** | Themes are data and cannot change structure, so a structural need becomes a fork | Template overrides (Magento, Hugo, Plasma look-and-feel packages) silently go stale; a Plasma global theme running code deleted user files in 2024 |
| **Portability vs fit** | A portable widget is bland everywhere | A fitted widget belongs to one shell (MESH today) |
| **Stable internals vs freedom to restyle** | Nothing can be restyled except what the author thought of | Userstyles and GNOME extensions break on every release |
| **Ownership vs updates** | Store-installed, read-only, cannot be tweaked | shadcn/ui: you own the copy and never get an update again |

Resolving them, instead of picking a side, takes five rules. Each mechanism in
§3 exists to enforce one of them.

1. **Both sides speak only to a contract, and every contract entry has a
   default.** A component that knows nothing about a design language still
   renders; a language that knows nothing about a component still restyles
   most of it. (Tokens do this today. Context and patterns extend it.)
2. **Choices are negotiated, not enumerated.** A language states an ordered
   preference (`needle`, else `dial`, else `bar`); a component or skin states
   what it supports; the resolver picks the first match. Unknown values degrade
   instead of breaking. This is content negotiation and font stacks applied to
   design.
3. **Structure changes only at declared seams.** Slots, patterns, parts, views.
   Never a selector into internals, never a text patch against markup the
   author may reflow.
4. **Looks are data or zero-capability code.** Anything a user installs to
   change appearance can hold no capability, so "download a look" never needs
   a security review.
5. **Fit is measured and attributed, not promised.** The compiler knows where
   every style value came from. Use that to tell the user, before download,
   what will and will not adapt, and to tell a bug reporter whose rule drew a
   pixel.

---

## 2. Prior art

From general knowledge, not a fresh reading of current documentation.

| System | What worked | What broke, and why | Taken into this design |
| --- | --- | --- | --- |
| **QStyle** (Qt Widgets) | `styleHint`, `pixelMetric`, `drawControl`: one widget set, native on every platform | Hints are a closed enum owned by Qt; a custom widget must route everything through the style or look foreign; styles are C++ plugins; QSS switches a widget to a separate style engine and drops the native one | Hints must be data with defaults, not an enum the platform owns. Two styling engines for one node is a trap. |
| **Qt Quick Controls 2** | Behaviour in templates (`T.Button`), visuals per style; a fallback style chain | Style fixed at startup; covers controls only; a third-party control looks right only if its author ships a variant per style | The behaviour/visual split is right; the fallback chain is essential; stopping at controls is why shells still fork. Lift it to shell idioms. |
| **GTK3 CSS → GTK4 + libadwaita** | Style classes as semantic API (`.card`, `.pill`, `.suggested-action`); named colours; accent colour | GTK3 themes selected internal node names and broke apps. libadwaita's answer was to stop third-party theming | Semantic names as API work. Reaching into internals does not. The answer to breakage is a contract, not a ban. |
| **KDE Plasma** | Compact and full representation; `formFactor` and `location` from the container; colour scheme, Plasma style, icons and layout selectable separately; a Global Theme bundles them | Plasma Style covers Plasma's own components; third-party plasmoids ignore it. Global themes may ship code | Container tells content its form. Orthogonal axes bundled but separable. Look bundles must not run privileged code. |
| **Material You / Material 3** | Palette as a function of a seed colour; reference → system → component token tiers; shape, motion and type as scales; component variants | Only apps built on M3 components fit; variants are a closed set | Scales beat enums. A palette can be generated. Tiered tokens with defaults (MESH has this). |
| **SwiftUI** | `Environment` values flow down; a container sets `controlSize`, `labelStyle(.iconOnly)`; **style protocols** (`ButtonStyle`, `GaugeStyle`, `LabelStyle`) receive a typed configuration and return any view; semantics survive restyling | Only Apple defines the style protocols that system containers honour; styles are not user-installable | The closest prior art to §3.3. A pattern is a style protocol declared as data in an interface module; a skin is a downloadable style. |
| **Web: custom properties, `::part`, `::theme`** | Custom properties cross shadow boundaries and became the theming API; `::part` works because parts are declared | `::theme` (style a part anywhere below) never shipped; `exportparts` is verbose; `:deep`-style escapes recreate the internals problem | Declared parts yes (shipped in MESH). No deep selectors. |
| **Design tokens (DTCG format), Figma variables and modes** | Aliasing tiers; a Figma frame sets a *mode* (dark, dense, brand B) for its subtree | Tokens are scalars; structure is out of scope | Subtree-scoped modes are exactly context (§3.2). |
| **Headless UI (Radix, React Aria, Headless UI)** | Behaviour and accessibility with no styling; consumers bring markup | Consumer must write all markup | Domain models (rethink rung 4). Pattern semantics live in the wrapper, not the skin (§3.3). |
| **shadcn/ui** | Copy the component source into your project; full ownership; a registry and CLI | No update path; every copy drifts | Ownership is wanted. Give it as a tracked single-file eject with a merge base (§3.7), not a loose copy. |
| **Flutter `ThemeExtension`** | Typed, package-defined theme additions with interpolation | Each package's extension must be filled by each app theme: N × M data unless defaults exist | Module tokens must default through the contract (shipped rule). |
| **Svelte / Vue scoped CSS** | Isolation by default | `:deep()` is the escape hatch everyone uses | Module-scoped rules (shipped); no `:deep`. |
| **Neovim highlight groups, Emacs faces** | Plugin groups *link* to standard groups by default, so any colourscheme covers any plugin; schemes may tune a plugin's groups | Advice and monkey-patching break across versions | Default-link is the N + M trick, proven at ecosystem scale. Same rule for skins: every pattern has a default skin. |
| **Minecraft resource packs vs mods; Factorio** | Resource packs are data, stack in order, replace assets by stable path, and are safe. Factorio mods declare dependencies and patch a shared prototype table in ordered phases | Code mods break every version | Data-only looks scale. Overrides addressed by stable names stack cleanly. |
| **Skyrim / Nexus, Mod Organizer 2** | A virtual file system keeps the base install untouched; per-profile mod lists; conflict viewers | Record-level last-wins conflicts; pairwise compatibility patches (the N × M failure in its purest form) | User changes live outside the store, per profile (MESH has this). Never design something that needs a patch per pair. Show conflicts. |
| **Waybar, eww, AGS, Quickshell** | Waybar's stable ids and state classes (`#battery.warning`) made `style.css` shareable | Everything else is one user config; nothing is reusable | Stable names plus state get far. Free-form configs do not compose. |
| **Nix** | Immutable store; `override` on declared arguments; overlays as layers; pinned inputs | `overrideAttrs` and patches against internals break on updates | Overrides should target declared arguments. Patches are the last resort and must be tracked. |

Common result: **the durable systems separate meaning from look with a small
contract that has defaults, and they restrict overrides to declared names.**
None of them does it for shell idioms, and none makes fit visible before
installation. Those two are where this design goes further.

---

## 3. The design

### 3.0 Layers

```text
host        providers serve service interfaces            (machine)
model       headless domain presentation state            (domain module, Luau library)
view        a public component that presents a model      (domain module; region contribution)
            in a region, written in patterns and elements
pattern     presentation contract: level, readout, …      (interface module; data)
skin        implementation of a pattern                   (zero-capability ui module)
language    tokens + context + skin bindings              (theme module; data)
palette     colour roles only                             (theme module; data)
shell       surfaces, regions, placements                 (composition + private chrome)
profile     the user's deltas                             (settings; data)
```

Who decides what:

| Question | Decided by | Mechanism |
| --- | --- | --- |
| What does audio volume mean (percent, mute, icon, label)? | model | library export |
| Which idioms present it here (a level, plus a device list)? | view | template |
| What does a level look like in this design language? | language → skin | `skins` binding |
| How big, which orientation, which form? | the region it sits in | slot context |
| Colours, radii, spacing, motion? | language and palette | tokens |
| This one placement should differ | shell, then user | variant props, overlay ops |

### 3.1 Style hints: accepted as context, rejected as a style taxonomy

The preliminary proposal was a versioned enumeration in the token contract
(`shape`, `density`, `motion`, `ornament`, `iconStyle`) that components read to
switch internal variants. Going through each:

| Proposed hint | Verdict | Reason |
| --- | --- | --- |
| `shape: sharp \| rounded \| pill` | **Reject as a hint; it is already tokens** | `--radius-*`, `--shape-corner-*` and `corner-shape` ([04 §12.1](../../../docs/spec/04-styling.md)) express it continuously. A component that reads the tokens needs no branch. An enum would be a lossy second copy of the radius scale. |
| `motion: none \| snappy \| springy` | **Tokens for the feel; one context key for the amount** | Duration and curve tokens already accept `steps()` and `spring()`. The only categorical fact is how much motion the user tolerates: `motion: full \| reduced \| none`. |
| `density: compact \| regular \| spacious` | **Accept as context** | Categorical, orthogonal, set by language, user *and* region. Languages map it to spacing and target-size tokens, so most components honour it without branching. |
| `ornament: none \| outlined \| glass \| retro` | **Reject** | Not an axis. "Retro" is a design language, not a value of a dimension; an enum of styles forces every component to grow a branch per style, which is N × M moved into `if` statements, and the platform would own the list. The material group (contract 1.2) covers surface treatment; skins cover idiom shape. |
| `iconStyle` | **Split** | Icon axes (`--icon-fill`, `--icon-weight`) and pack chains are shipped. The categorical remainder is "pictograms or words": `glyphs: icon \| label \| both`. |
| Typography scale | Tokens (shipped) plus two new roles (§3.2) | |
| Sound | Not a hint. A sound pack is a resource chain like icons, behind `mesh.sounds`. Out of scope here; listed in §9. | |
| Haptics | Reject. No hardware story on desktop shells. | |

The test for a context key: **it is categorical, it cannot be derived from a
token, more than one writer needs to set it, and a component can respond to it
in CSS.** Four to six keys pass. Styles do not.

### 3.2 Context

**What it is.** A small typed key space of enumerated values that inherits down
the tree, like Figma modes or SwiftUI environment values.

Version 1 vocabulary, added to the token contract as 1.3 (same file,
`semantic-tokens-v1.json`, new `context` section; same rules: minor versions add
keys or values, every addition has a default and a fallback):

| Key | Values (→ fallback) | Default | Written by |
| --- | --- | --- | --- |
| `orientation` | `horizontal`, `vertical` | `horizontal` | region (slot), surface |
| `edge` | `top`, `bottom`, `left`, `right`, `none` | `none` | surface placement, region |
| `form` | `glyph` → `compact` → `regular`; `expanded` → `regular` | `regular` | region (slot) |
| `density` | `compact`, `regular`, `spacious` | `regular` | language, user, region |
| `glyphs` | `icon`, `label`, `both` | `icon` | language |
| `motion` | `full`, `reduced` → `none` | `full` | user (accessibility), language |

- **Open values with fallback.** A language may set `glyphs: ["ascii", "label"]`.
  A component that gates on `label` matches; one that knows `ascii` matches
  first. Namespaced private keys (`@retro/lang.phosphor: amber | green`) are
  allowed under the same rule as module tokens and are not public vocabulary.
- **New scalar roles in 1.3** so that fewer things need a key:
  `--typography-label-transform` (`none`, `uppercase`; needs `text-transform`,
  which `docs/css-coverage.md` does not list, so this includes implementing it),
  `--control-target-min` (minimum hit size; density maps to it),
  `--typography-numeric-features` (default `tnum`).

**Writers, lowest to highest.** Contract default → language (theme manifest) →
user (`shell.theme.context`) → shell (`compose.context`) → region (slot) →
author instance attribute. The accessibility writer for `motion` sits above all
of them, as accessibility tokens do today.

**Syntax.**

```json
// theme manifest: data, readable without parsing CSS
"themes": [{ "id": "amber-crt", "tokenContract": "1.3",
             "context": { "glyphs": ["ascii", "label"], "density": "compact" } }]
```

```xml
<!-- a region tells its contents what they are in -->
<slot name="end" extension-point="mesh.panel.item" mode="customizable"
      context:orientation="vertical" context:form="glyph" />

<!-- an island binds it, so form changes at runtime -->
<slot name="activity" extension-point="mesh.island.activity"
      context:form={expanded and "expanded" or "compact"} />
```

```css
/* component style: gates whether rules match, like @container */
@context (orientation: vertical) { .clock { flex-direction: column; } }
@context (glyphs: label)         { .vol-glyph { display: none; }
                                   .vol-word  { display: flex; } }
@context (form: glyph) and (density: compact) { .frame { padding: 0; } }
```

```lua
-- script and template: reactive read, for the rare structural case
{#if context.form == "expanded"} … {/if}
```

Theme CSS may use `@context` too, which is how a language implements density
once for everything:

```css
@context (density: compact) { :root { --spacing-md: 6; --control-target-min: 28px; } }
```

**Resolution and cost.** A context set is interned to an integer per distinct
combination. The surface root carries the set composed from contract, language,
user and shell. A slot or component-instance wrapper that writes a key derives
a child set; nodes inherit the set id the same way they inherit text values.
`@context` rules enter the rule index with a predicate over set ids, evaluated
once per (rule, set id) and cached. The component memo key gains the set id.
Change classes:

| Change | Work |
| --- | --- |
| Language, user or shell key changes | new theme revision; same path as a theme switch |
| Static slot value | none after first style resolution |
| Bound slot value changes (island) | inherited-value invalidation for that subtree; template rebuild only where a `{#if context…}` reads it |
| Per frame | nothing |

This replaces the rethink's slot `context` section (its step 6) with a superset:
the same channel carries design-language facts and region facts, and CSS is the
default way to respond, for the reason [04 §6.1](../../../docs/spec/04-styling.md)
gives for window-state pseudo-classes: the value changes from outside the
component, so a script variable would disagree with reality.

**Region contracts declare their context.** An extension point lists the keys
its hosts supply and the forms it may ask for, so a contributor knows what to
handle and doctor can check that it does:

```json
"mesh.panel.item": {
  "version": "1.1", "multiple": true,
  "context": { "orientation": true, "edge": true, "density": true,
               "form": ["glyph", "compact", "regular"] },
  "signals": { "active": "bool = true", "urgency": "enum(low, normal, high) = normal" }
}
```

`signals` is the opposite direction: typed state a contribution publishes to
its host (`self.region.active = media.playing`). A host reads it per slot item.
The island needs it (§5e); a bar can use it to hide inactive items. Context
flows down, signals flow up, both typed by the region contract.

### 3.3 Patterns and skins (the main bet)

**Claim.** Shell widgets are made of very few idioms. The grain report's top
domains (audio 27 readers, power 28, brightness 9, system 16, network 23) are
nearly all "a quantity with an icon and a label, sometimes adjustable". If the
idiom is a contract, a design language implements it once and every widget
written against it fits, including ones downloaded later from authors who never
saw that language.

**A pattern** is a presentation contract declared as data in an interface
module, exactly as service contracts and extension points are:

```json
{
  "name": "@mesh/patterns-interface",
  "mesh": { "apiVersion": "0.1", "kind": "interface",
    "patterns": {
      "mesh.pattern.level": {
        "version": "1.0",
        "props": {
          "value": "float", "min": "float = 0", "max": "float = 1",
          "label": "string", "caption": "string?", "icon": "icon?",
          "state": "enum(normal, muted, warning, critical, unavailable) = normal",
          "adjustable": "bool = false", "step": "float?"
        },
        "callbacks": { "onchange": "(value: float)", "onactivate": "()" },
        "slots": { "detail": "optional" },
        "semantics": { "role": "meter", "role.adjustable": "slider",
                       "name": "label", "value": "value", "min": "min", "max": "max" },
        "forms": ["glyph", "compact", "regular", "expanded"]
      }
    }
  }
}
```

**A view uses it the way a frontend uses a service interface:**

```html
<!-- @mesh/audio  src/volume.mesh : the whole view -->
<template>
  <Level part="level" value={vol.percent} max={100} label={vol.label}
         caption={vol.text} icon={vol.icon} state={vol.state}
         adjustable onchange={vol.set} onactivate={vol.toggle_mute}>
    <Devices slot="detail" />
  </Level>
</template>
<script lang="luau">
local Level   = require("mesh.pattern.level@>=1.0")
local Devices = require("./devices.mesh")
local vol     = require("@mesh/audio/model").volume()
</script>
```

**A skin implements it.** A skin is an ordinary `.mesh` component whose props
are fixed by the contract; it may add its own tunable props and tokens.

```html
<!-- @mesh/tapedeck-skins  src/needle.mesh -->
<template>
  <button class="vu" part="frame" onclick={props.onactivate} onscroll={nudge}>
    <box class="vu-face">
      <text class="vu-unit">VU</text>
      <box class="vu-needle" style:transform={angle} />
    </box>
    <text class="vu-value" part="value">{props.caption}</text>
  </button>
</template>
<script lang="luau">
angle = computed(function()
    local f = (props.value - props.min) / (props.max - props.min)
    return string.format("rotate(%ddeg)", -50 + math.floor(f * 100))
end)
</script>
```

```json
// @mesh/tapedeck-skins module.json
"kind": "ui",
"provides": { "skins": {
  "mesh.pattern.level": [{ "id": "needle", "entry": "src/needle.mesh",
                           "forms": ["compact", "regular"] }] } }
```

**A language binds skins, as an ordered preference:**

```json
"themes": [{ "id": "tapedeck", "extends": "@mesh/material:material",
  "skins": { "mesh.pattern.level":   ["@mesh/tapedeck-skins:needle"],
             "mesh.pattern.selector": ["@mesh/tapedeck-skins:piano-keys"] } }]
```

The theme stays data. The code lives in a UI module the theme names in
`uses.modules`, so installing the theme's bundle brings it.

**The symmetry is the point.**

| Services (shipped) | Presentation (new) |
| --- | --- |
| interface contract | pattern contract |
| backend provider | skin |
| `require("mesh.audio@>=1.0")` | `require("mesh.pattern.level@>=1.0")` |
| provider chosen by host preset / profile | skin chosen by language / shell / user |
| sole-provider inference | default skin from `@mesh/base` |
| provider fails → quarantine, failover | skin fails → default skin, bounded error placeholder |
| frontend never names a backend | view never names a skin |

Authors already understand the left column. The right column is the same idea
one level up, and it reuses contract parsing, version ranges, graph diagnostics
and the type grammar.

**Rules.**

- **Every pattern has a default skin** in `@mesh/base` built from core elements
  and contract tokens only. This is the Neovim default-link rule: a pattern is
  never unresolved.
- **Skin modules hold no capabilities.** A module that provides skins may
  declare at most `theme.read` and `locale.read`; anything else is a manifest
  error. A skin sees only its props. So a "retro look" bundle (theme + skins)
  installs with no confirmation, as a theme does today.
- **Semantics come from the pattern, not the skin.** The synthetic wrapper node
  that every component instance already has
  ([03 §2.2](../../../docs/spec/03-components.md)) takes role, name, value and
  range from the contract's `semantics` block and the instance's props. A skin
  made of box-drawing characters is still a slider to a screen reader, and
  still steps with arrow keys, because the wrapper owns that. A skin that
  contains a native control (`<slider>`) hands the role to it. Doctor reports a
  skin whose interactive nodes sit outside the wrapper's semantics. This keeps
  [00 §4](../../../docs/spec/00-philosophy.md): shared standards are not
  optional, even for art.
- **A pattern is not an element.** The element admission test (00 §4) asks for
  runtime behaviour needing one implementation. Core gets one generic mechanism
  (late-bound component reference, wrapper semantics from contract data); it
  does not learn what a "level" is. New patterns need no Rust release.
- **Disclosure belongs to the skin.** How the full control is reached from the
  compact one is a design-language decision: the default skin opens a popover
  with the expanded form and the `detail` slot; Amber's cell skin adjusts
  inline and has no popover; an island skin morphs in place. The view supplies
  content, not navigation.
- **Using patterns is never required.** A view may use raw elements; it then
  gets tokens and context but not skins, and the fit report says so. Art-directed
  private chrome keeps full freedom.

**Skin selection ladder** (lowest to highest; the same shape as the prop
ladder in [03 §4](../../../docs/spec/03-components.md)):

1. contract default skin;
2. language `skins` binding (first installed entry that supports the form);
3. shell: `compose.skins` for the shell's look scope;
4. author instance: `<Level skin="@mesh/skins:dial"/>`, for a widget whose
   identity is its presentation;
5. placement: `nodeSlots[].skins`, then the user's per-placement setting.

Form negotiation runs inside each step: a skin that does not list the requested
form is skipped for that form, following the form's fallback chain.

**Resolution and cost.** At theme compose (the load-time cascade,
[04 §3](../../../docs/spec/04-styling.md)) the shell builds one table per look
scope: `(pattern, form) → component definition`. A compiled template holds a
pattern reference; mounting reads the table once. A theme switch remounts only
pattern instances whose resolved definition changed. A live form change (island)
keeps the instance when the same skin serves both forms, and remounts with morph
identity (§3.8) when it does not. Nothing is looked up per frame.

**First pattern set.** Small on purpose; each is justified by duplicated markup
found in the tree.

| Pattern | Presents | Evidence in shipped modules |
| --- | --- | --- |
| `level` | a quantity, optionally adjustable | volume, brightness, battery, CPU, memory, signal: sliders, VU needles, box-drawing cells, ladders |
| `readout` | a short value with optional caption | clocks (45 modules), percentages, temperatures, window title |
| `indicator` | a state: icon, label, badge | network, bluetooth, DND, tray, charging |
| `action` | something to activate, with tone and pressed state | power, launcher button, toggles, transport keys |
| `selector` | an ordered set with one active member | workspaces (20 near-identical loops), tabs, Tapedeck's piano keys |
| `entry` | a row: leading, title, subtitle, trailing | launcher results, notifications, network lists |
| `tile` | a titled container | dashboard cards, quick-settings tiles |
| `sheet` | a transient panel | popovers, flyouts |

### 3.4 Design language and palette as separate axes

Today one theme fixes everything, and 25 of 28 profiles pin a theme. `extends`
already made Nord, Gruvbox, Catppuccin and Tokyo Night into ~97-line colour
files over Material. Formalize what they already are.

- **Language**: a theme contribution that sets non-colour groups, context and
  skin bindings. One active (`shell.theme.active`, unchanged).
- **Palette**: a theme contribution marked `"palette": true`, restricted to the
  `color` group and `--window-*` colours (doctor error otherwise). One active
  (`shell.theme.palette`, optional), composed over the language.
- A language states which palettes make sense: `"palettes": "any"` (Material,
  Glass, Zenith) or `"palettes": ["@mesh/amber-crt:amber", "@mesh/amber-crt:green"]`
  (an art-directed language that only makes sense in its own phosphor colours).
- **No new module kind.** Both are theme contributions; [01 §3.2](../../../docs/spec/01-module-system.md)
  rejected a mixed resource kind for reasons that still hold.
- "One theme active at a time" ([04 §1](../../../docs/spec/04-styling.md))
  becomes "one language and at most one palette". The incoherence that rule
  prevents came from mixing two full token sets; a palette cannot set shape,
  spacing or motion, so it cannot produce it.
- **Later, optional:** a generated palette. `shell.theme.palette = { "seed":
  "#7A5AF8" }` or `{ "seed": "wallpaper" }` derives the colour roles as tonal
  palettes (the Material You idea). It is one core function and gives every
  language unlimited palettes. Listed as a late step.

**User axes.** `mode` (shipped) plus `shell.theme.context` for `density` and
`motion`. These are the Figma-mode axes: any language, any palette, any density.

**Look scope for art-directed shells.** `themeBinding: paired` today means the
shell's own surfaces take surfaces *and ink* from module tokens so they keep
their design under any user theme. That duplicates a theme inside module
tokens (`@mesh/crt-material`, per-shell `--deck-*` ink). Replace the mechanism,
keep the meaning: under `paired`, the shell's own roots (the private modules of
its bundle) resolve tokens, context and skins from the paired language, and
every other surface (Settings, launcher, menus) resolves from the user's. Two
look scopes, each an ordinary immutable theme snapshot. Surfaces already keep
their own theme snapshot across a profile switch
([overview](../../../docs/architecture/overview.md)), so per-surface snapshots
exist as machinery; how far that generalizes is unverified (§10).

A third-party widget placed in Amber's status line is inside Amber's look
scope, so it gets Amber's tokens, context and skins. That is the whole goal in
one sentence.

### 3.5 Views over models

Kept from the rethink (rung 4) with three additions.

- A **view** is a public component of a domain module that presents a model in
  a region. It declares what it presents so it can be swapped:

  ```json
  "provides": { "extensionPoints": { "mesh.panel.item": [
    { "id": "volume", "entry": "src/volume.mesh", "presents": "@mesh/audio/model#volume" } ] } }
  ```

- **View swap.** A shell, a language pack or the user may replace one view with
  another that presents the same model in the same region:

  ```json
  "compose": { "views": { "@mesh/audio:volume": "@retro/views:volume-knob" } }
  ```

  A theme may list the same map under `views` as a recommendation; it is
  applied only when the target is installed and passes the rule below.
- **A swap never widens access.** If the replacement module's capability set is
  a subset of the replaced module's, the swap is silent. Otherwise it is an
  ordinary capability review showing the difference. A view has no way to reach
  a service except its own module's grants; the model is a library and grants
  nothing ([00 §7](../../../docs/spec/00-philosophy.md)).
- **Models get a typed surface.** `mesh-shell types` already generates
  declarations for contracts; emit the same for a module's library exports, and
  let `module api diff` (rethink §3.6) cover them. That is the "typed model
  contract" a view pack targets. No new contract kind: a model is frontend
  presentation logic, and 00 §5 keeps display state out of service contracts.

With patterns in place, a view swap is needed only when the *arrangement* must
change (a knob with a device carousel instead of a level with a list). Most
"this widget does not fit my shell" cases stop at skins.

### 3.6 Adaptation surface and the fit report

**Derived, not declared.** Authors forget and flatter. The compiler already
knows everything needed, so it emits an adaptation record per public entry into
the installed graph, and `bundle.json`/the index carries it so it is shown
before download.

```json
"adaptation": {
  "tokens":   { "contract": 14, "module": 3,
                "literals": { "color": 0, "radius": 2, "font-family": 1 } },
  "context":  { "orientation": ["horizontal", "vertical"],
                "form": ["glyph", "compact", "regular"], "glyphs": ["icon"] },
  "patterns": { "mesh.pattern.level": ">=1.0" },
  "rawIdioms": [],
  "parts":    ["frame", "level"],
  "variants": { "layout": ["inline", "stacked"] },
  "regions":  ["mesh.panel.item", "mesh.dashboard.card", "mesh.overlay.osd"],
  "independent": false
}
```

`rawIdioms` lists places where the view hand-builds something a pattern exists
for (a `<slider>` or `<meter>` bound to a service value, a text node formatted
from a clock). It is a heuristic and is labelled as one.

**Static fit** (`mesh-shell doctor --fit [<module>] [--theme <id>]`, the LSP,
Settings, the install review). For a component and a language, compare the
record with the language's *demands*: the context keys it sets away from
default, the patterns it binds skins for, and the token groups where it departs
from its base.

```text
$ mesh-shell doctor --fit @bob/clock --theme @retro/terminal
@bob/clock 1.4.0 under @retro/terminal            fits with gaps (6 of 9 demands)
  automatic   colour, spacing, motion, density      contract tokens
  automatic   orientation                           honours @context (orientation)
  gap         glyphs: ascii → label                 shows an icon; no @context (glyphs) rule
  gap         readout skin @retro/skins:bracket     formats time in a <text>; does not use mesh.pattern.readout
  gap         2 literal radii, 1 literal font       src/main.mesh:41, :58, :63
  ways to close the gaps, cheapest first
    1  another view of the same model:  @mesh/clock:clock   (fits: 9 of 9)
    2  user stylesheet on declared parts: frame              (fixes the radii)
    3  mesh-shell module eject @bob/clock src/main.mesh      (5-line change, tracked)
```

**Measured fit** (headless; `tools/headless-shell fit <profile>`). The runtime
tracks provenance of resolved values (`ContractDefault`, `themes which`). Mount
the component under the language and report, weighted by painted area, the
share of paint-affecting values whose provenance is a token or a prop defaulted
from a token, and the values that fall outside the language's scales (a 12 px
radius where the radius scale is `{0}`). No screenshot comparison, no model:
it is a deterministic read of the retained tree, so it can run in CI and in
`shell try`.

**What it is for.**

- Pickers (widget palette, Settings › Modules, the composition editor) sort and
  label by fit under the active language. "Fits", "fits with gaps", "plain"
  (tokens only), "independent" (declared `mesh.theme.independent`).
- The install review of a widget shows fit under the user's active language. A
  language's review shows which installed widgets it reaches.
- Authors get a concrete to-do list instead of a guideline document.
- The inspector shows, for any node, which layer supplied each value (theme,
  `@module` block, skin, user stylesheet, overlay). **This is the answer to
  "don't theme my app":** the bug goes to whoever drew the pixel.

It is a report, not a gate. A score with no reasons is not shown anywhere.
`independent: true` remains an honest opt-out.

### 3.7 Overrides that survive updates

The candidate was "per-placement overrides as tracked, rebasable patches".
Split it, because the two halves have different stability.

**(a) Overlay operations: data, anchored on declared names.** Stored in the
profile, validated like any setting, applied by the compiler to the template
before lowering (cache key: source fingerprint + overlay fingerprint; no
runtime cost).

```json
"@mesh/audio": { "overlays": { "@mesh/panel#top/end:volume": [
  { "op": "hide",  "part": "value" },
  { "op": "skin",  "part": "level", "use": "@mesh/skins:dial" },
  { "op": "props", "set": { "scroll_sensitivity": 2 } },
  { "op": "text",  "part": "caption", "t": "my.volume" },
  { "op": "icon",  "part": "glyph", "name": "audio-headphones" }
] } }
```

Closed op set: `hide`, `order`, `skin`, `props`, `text`, `icon`. Targets are
parts, pattern instances and slots, never classes or tree positions. An update
that removes a part makes that op inert with a diagnostic, and the op stays
stored, exactly as stale `::part()` rules behave today. This is Kustomize or
Android resource overlays, not quilt: nothing to rebase because nothing is
positional.

**(b) Partial fork: eject one file, tracked.**
`mesh-shell module eject @bob/clock src/main.mesh` records the upstream file's
digest as the merge base and copies that one file into the fork store. The rest
of the module keeps following upstream. On update, an unchanged upstream file
needs nothing; a changed one gets a three-way merge, and a conflict is a
refusal point in the update transaction (the shipped `--keep`/`--replace`
choice). `module diff --upstream` prints the patch to send to the author. This
is shadcn's ownership with an update path, and a much smaller diff surface than
the whole-module fork that ships today
([02 §4.1](../../../docs/spec/02-installation.md)).

Free-form markup patches without a merge base are rejected: that is the GNOME
extension and userstyle failure.

### 3.8 Representations and morphing

A component that changes shape (island compact ↔ expanded, a bar item that
opens into a card) is **one instance with one state** whose template branches
on `context.form`. Two additions make it morph instead of cut:

- **`morph="name"`** on an element. When a rebuild or a skin remount replaces a
  subtree, an outgoing and an incoming node with the same morph name, in the
  same component instance or pattern instance, are treated as the same node by
  the layout animator: the new one starts from the old one's painted rect.
  Everything else (lay out once at the final state, animate painted rects,
  size the surface to the envelope) is the shipped layout animation
  ([design](2026-12-09-layout-animation.md)). This is the "shared element
  transition within one surface" gap recorded in
  [design capabilities](2026-11-13-design-capabilities.md), scoped to the
  smallest useful case.
- **Regions request forms.** The contract lists the forms a host may ask for
  (§3.2); the host binds `context:form`. A contribution that lacks a form falls
  back along the form chain, so an old widget in a new island shows its
  `compact` form instead of nothing.

No `representations` manifest section and no second component per form: Plasma
needs two because QML items cannot morph into each other; MESH's FLIP animator
can.

### 3.9 Candidates evaluated

| Candidate | Verdict |
| --- | --- |
| Style hints as enumerations | Transformed into context with fallback (§3.1, §3.2) |
| Design language as a first-class artifact separate from palette | Accepted as two axes of the theme kind, no new kind (§3.4) |
| Components declaring adaptation surfaces | Accepted, but derived by the compiler (§3.6) |
| Views as swappable modules over typed models | Accepted as one rung; demoted behind skins (§3.5) |
| Fit score | Accepted as a reasoned report; static plus provenance-measured (§3.6) |
| Overlays as rebasable patches | Split: anchored ops (accept), single-file tracked eject (accept), free patches (reject) (§3.7) |
| Semantic layout: component states intent, language decides rendering | Accepted at idiom granularity as patterns (§3.3). Rejected as a whole-UI abstract description: that is XForms and UIML, which died of lowest-common-denominator output. Arrangement stays in views. |
| Generative view synthesis | Rejected at runtime: not deterministic, not offline, not reviewable, and a look must hold no capability to generate anything. Accepted as an authoring aid outside the shell: `mesh-shell view scaffold --model audio --region mesh.panel.item` prints a deterministic template; an assistant working through the MCP surface ([12](../../../docs/spec/12-mcp.md)) can then write a 40-line skin and run `doctor --fit` and the headless render on it. The design helps by making the unit small and checkable, not by putting a model in the loop. |
| Provenance and safety | Accepted: skin modules hold no capabilities; view swap is silent only for a capability subset (§3.3, §3.5) |

### 3.10 The reuse ladder, revised

Use the highest rung that works. `doctor --fit` names the rung.

| Rung | Mechanism | Who does the work | How often |
| ---: | --- | --- | --- |
| 0 | Contract tokens | nobody | automatic |
| 1 | Context (`@context`) | widget author, once, in CSS | automatic afterwards |
| 2 | Pattern skins | language author, once per pattern | automatic for every pattern-built widget |
| 3 | Module tokens, parts, `@module` blocks | theme author per widget; user stylesheet | per widget worth tuning |
| 4 | Variant props | shell or user, per placement | data |
| 5 | Overlay ops | user, per placement | data |
| 6 | View swap over the model | shell or pack author | ~60 lines |
| 7 | Eject one file (tracked) | user | a diff |
| 8 | Private chrome; whole-module fork | shell author | code |

Rungs 0–2 are N + M. From rung 3 down the cost is per pair, and the ladder's
job is to make reaching those rungs rare.

---

## 4. Tooling surfaces

| Surface | What it shows or does |
| --- | --- |
| **LSP** | `@context (` completes keys and values, with the fallback chain in hover. `require("mesh.pattern.` completes patterns; pattern tags complete contract props and callbacks. In a skin file, `props.` completes the contract's fields. Theme manifests complete `context`, `skins` (installed skins for that pattern) and `palettes`. A code lens on a view shows fit under the active language. Quick fixes: "replace literal with nearest scale token", "wrap in `@context (glyphs: label)`", "use `mesh.pattern.level` here". |
| **doctor** | `--fit` (§3.6). `--grain` gains: views by pattern coverage, shells by private domain markup. New diagnostics: `context_value_unhandled` (a region can request a form the contribution has no rule for and no fallback reaches), `skin_requests_capability`, `skin_semantics_outside_wrapper`, `palette_sets_non_color`, `view_swap_widens_capabilities`, `overlay_target_missing`, `pattern_unresolved` (never, by the default-skin rule, except a missing `@mesh/base`). |
| **Settings › Appearance** | Three pickers: language, palette, density/motion. Under the language: "Reaches 31 of 34 installed widgets fully, 2 with gaps, 1 independent", expandable to the fit lines. |
| **Settings › Modules, widget palette, composition editor** | Fit badge under the active language; per-placement skin and overlay controls generated from the adaptation record (parts to hide, skins available for each pattern instance, variants). |
| **Inspector** | Per node: context set, resolved skin and which ladder step chose it, value provenance per property. |
| **CLI** | `mesh-shell module api <id>` prints the adaptation record. `mesh-shell theme skins [<theme>]` prints the resolved table. `mesh-shell module eject`, `module diff --upstream`. `mesh-shell view scaffold`, `skin scaffold <pattern>`. |
| **Headless** | `headless-shell fit <profile>` (measured fit); `headless-shell matrix --widgets … --themes …` renders the cross product to a contact sheet, the regression check for the whole idea. |

---

## 5. Worked examples

### (a) One volume widget in four shells

The module is `@mesh/audio` (a domain module per the rethink §3.4) with the view
shown in §3.3. It is installed once. Nothing below edits it.

| | Glass | Amber CRT | Tapedeck | Minimal tiling bar |
| --- | --- | --- | --- | --- |
| **Tokens** | glass material tiers, pill radius, spring curves | phosphor colours, radius 0, mono font, stepped curves, uppercase label role | brushed-metal surfaces, radius 0, bevel shadows | flat surface, radius 0, no shadows |
| **Context** | region: `form: compact`, `orientation: horizontal` | language: `glyphs: ascii → label`, `density: compact`; region: `form: compact` | region: `form: regular` | language: `glyphs: label`, `density: compact`, `motion: none`; region: `form: glyph → compact` |
| **Skin for `level`** | default: icon button, popover with pill slider and the `detail` slot | `@mesh/amber-skins:cells` → `VOL ▮▮▮▮▯▯ 40%`, click a cell to set, no popover | `@mesh/tapedeck-skins:needle` → VU face, rocker keys | `@mesh/skins:text` → `vol 40%`, scroll to change |
| **Variant props** | none | none | none | none |
| **Overlay** | none | user hides the percentage: `{ "op": "hide", "part": "value" }` | none | none |
| **View swap** | none | none | none | none |
| **Semantics** | native slider in the popover | wrapper: slider, "Volume, 40%", arrow keys step | wrapper: slider | wrapper: slider |
| **Lines the shell author wrote for volume** | 0 | 0 (the cells skin, ~45 lines, also draws CPU, memory and battery) | 0 (the needle skin also draws battery) | 0 |

Today the same four cost about 60 lines in `volume-widget` plus a popover
module, ~70 in `amber-status`, ~90 in `tapedeck-deck` and a private rail
component in `phosphor-rail`, each with its own mute, clamp and label logic.

### (b) A new "retro" language and a third-party clock

The user runs `mesh-shell install @retro/terminal`.

1. The bundle holds a theme (language `terminal`, palettes `amber` and `green`)
   and `@retro/skins` (skins for `level`, `readout`, `indicator`, `selector`).
   No module in it holds a capability, so there is no confirmation. The review
   prints: "Reaches 31 of 34 installed widgets fully."
2. Selecting it restyles everything through tokens; context sets `glyphs:
   ascii`, `density: compact`; the skin table rebinds four patterns. Every
   pattern-built widget (`@mesh/audio`, `@mesh/power`, `@mesh/workspaces`,
   `@mesh/clock`) now renders in the language's idioms with no change to any of
   them.
3. `@bob/clock`, installed earlier, was written with raw elements. The fit
   report is the one printed in §3.6: colours, spacing and motion adapt; it
   still shows an alarm icon, keeps a 12 px radius and Inter, and does not get
   the bracketed readout.
4. Fixes, cheapest first. (i) Use `@mesh/clock`'s view for that placement: one
   click in the widget palette, which shows both with their fit. (ii) A
   stylesheet rule on `@bob/clock::part(frame)` fixes the radius. (iii) `module
   eject @bob/clock src/main.mesh`, replace the `<text>` with `<Readout>`, five
   lines; it stays tracked, and `module diff --upstream` produces the patch for
   Bob. After Bob merges it, the ejected file matches upstream and the fork
   dissolves.

### (c) An author publishing a widget

What they write:

- `module.json`: name, `kind: "ui"`, `uses.interfaces` and capabilities,
  `uses.patterns`, region contributions each with `presents`.
- The view, in patterns where an idiom exists, with `part` names on anything
  worth restyling, `<props>` for real variants, contract tokens in CSS.
- `@context` rules only where layout must change (`orientation`, `form`).

What they do not write: an adaptation declaration (derived), a variant per
design language, colour props for hosts to forward (the `menu_*` episode of
2026-12-15), `rail`/`compact`/`lcd` booleans.

What they run: `mesh-shell doctor --fit .` prints fit against every installed
language; `headless-shell matrix --widgets . --themes all` renders the contact
sheet. `mesh-shell module api .` prints the surface that is now under semver:
props, parts, slots, tokens, model exports, patterns used, context handled.
Publishing writes the adaptation record into the bundle manifest so indexes can
show it.

### (d) Amber CRT rebuilt

| Today | After |
| --- | --- |
| `@mesh/amber-crt` theme, 198 lines, mostly colour roles | language `amber-crt` (shape, type, motion, context, skin bindings) + palettes `amber`, `green` |
| `@mesh/crt-material` token family duplicating ink and surfaces for `paired` | deleted; the shell's look scope is the paired language (§3.4) |
| `amber-status`: private volume cells, battery meter, CPU meter, workspace list, clock, each with its own logic | chrome only: one row with region slots (`context:form="compact"`). Cells, bracketed readouts and field indicators are four skins in `@mesh/amber-skins`, shared with any widget dropped in |
| `amber-tube`, `amber-console` | stay private chrome: the bezel, the scanline material, the command line. That is the art, and it is not a widget |
| A downloaded weather widget looks like Material inside the tube | renders as `WX 12°C` through the readout skin, in phosphor, uppercase, square |

Amber becomes a language other shells can adopt: "Glass layout in the Amber
language" is a profile, not a project.

### (e) A dynamic-island shell

```text
@me/island (bundle)
  composition   roots: island surface (top, centred), host preset from the machine
  island        private chrome, ~150 lines: the pill, the arbiter, one slot
  theme         language "island": pill radius, spring curves, material tiers
```

```xml
<!-- @me/island-surface  src/main.mesh -->
<box class="island" class:open={expanded} onclick={toggle} onhoverintent={peek}>
  <slot name="activity" extension-point="mesh.island.activity"
        show={current} context:form={expanded and "expanded" or "compact"} />
</box>
```

- `mesh.island.activity` is a region contract with `context.form: [compact,
  expanded]` and `signals: { active, urgency }`. `@mesh/media`, `@mesh/audio`
  (as the level OSD), `@mesh/notifications`, a timer and the recorder each
  contribute their existing view; several already contribute it to
  `mesh.panel.item`.
- The arbiter is a model in the island module: of the contributions whose
  `active` signal is true, show the highest `urgency`, then the most recent.
- The media view marks its artwork `morph="art"` and its title
  `morph="title"`. When `form` flips, layout runs once at the expanded state
  and the artwork, title and pill animate their painted rects from the compact
  positions. The surface is sized to the envelope for the duration. No second
  component, no cross-fade.
- A widget that never heard of islands and only handles `compact` still works:
  `expanded → regular → compact` falls back, and the fit report for the island
  language says "no expanded form".
- Dependency: layer-surface envelope sizing (layout animation stage 3, in
  flight) for a top-level surface that grows; in-surface boxes and promoted
  popups already animate.

Porting from Quickshell, the owner writes the pill and the arbiter. The
activities are the domain modules everyone else uses.

---

## 6. What changes in the specification

| Chapter | Change |
| --- | --- |
| **00** | §3 vocabulary: add *pattern*, *skin*, *context*, *model*, *view*, *design language*, *palette*, *overlay*; state the interface:provider :: pattern:skin symmetry. §4: add "a pattern carries semantics above elements and is not an element"; semantics come from the pattern wrapper. §6: themes provide tokens, context and skin bindings and remain data. |
| **01** | §3: `mesh.uses.patterns`, `mesh.provides.skins`, `mesh.patterns` in interface modules, `provides.components`/`libraries` (rethink). §4.3: extension points gain `context` and `signals`; contributions gain `presents`. New §4.5 Patterns. §5.2: `compose.context`, `compose.skins`, `compose.views`, `nodeSlots[].skins`; `themeBinding: paired` defined as a look scope. §7: skin modules hold no capabilities; view-swap subset rule. §9: the new diagnostics. No new module kind. |
| **02** | Partial fork (`module eject`) beside the whole-module fork; adaptation record in bundle manifest and index entries; install review prints fit. |
| **03** | §1: `context` in script and template; pattern tags via `require`. §2.1: slots set context; overlay ops as a second persisted placement record. New §2.3: forms and `morph`. §4: the skin selection ladder beside the prop ladder. |
| **04** | §1: one language and at most one palette. §2: manifest `context`, `skins`, `views`, `palette`, `palettes`. §2.1: contract 1.3 (context vocabulary, three scalar roles). §3: cascade adds the context set and the skin table. §6.1: `@context`. §7: coherence enforcement folds into the fit report. §8: `theme skins`, `doctor --fit`. |
| **08** | `shell.theme.palette`, `shell.theme.context`, `<module>.overlays`, per-placement `skins`. §5: generated controls from the adaptation record. |
| **docs/frontend** | `mesh-syntax.md`: `@context`, `context:` attributes, pattern use, `morph`. A new guide, "Making a widget fit every shell", built around the ladder in §3.10. `docs/README.md` lists it. |

### What gets deleted

- Layout booleans that restate context: `compact`, `rail`, `lcd` on
  `glass-bar`'s clock; `side` props that restate `edge`.
- Colour-forwarding props: the nine `menu_*` props on `@mesh/profile-menu` and
  their relays through `@mesh/profile-switcher`.
- `@mesh/crt-material`, and the ink and surface halves of other per-shell token
  families that exist only to implement `paired`.
- `@mesh/volume-presentation` (into `@mesh/audio/model`, per the rethink).
- The nine `*-widget` modules and their popover modules (rethink step 5), now
  replaced by views over patterns.
- Private domain markup in art-directed shells: cells, needles, ladders,
  workspace loops, clocks. Their skins replace them.
- `hardcoded_color_in_component_style` as a separate diagnostic; it becomes one
  line of the fit report (the escape hatch comment stays).
- `glass-bar`'s `desktop_layout` enum, once its layouts are compositions over
  the same views.
- The rethink's separate slot-context proposal (its §4.4 `context` section and
  `slot.orientation` script read), superseded by §3.2.

---

## 7. Migration plan

Sizes as in the rethink: S under a day, M a few days, L a week or more. Each
step ships alone and leaves the tree working. `R<n>` refers to the rethink's
steps; landed so far are R1, R8, part of R2 and the declaration half of R11.
Module edits happen in a worktree.

| # | Step | Size | Core | Modules | Deletes |
| --- | --- | --- | --- | --- | --- |
| 1 | **Context v1.** Contract 1.3 `context` section; `@context` gate; `context:` on slots and instances; `context.*` in script; theme manifest `context`; `shell.theme.context`; `compose.context`. Supersedes R6's slot context. | M | style resolver, compiler, theme compose, LSP | `navigation-bar` slots set orientation and form; Material sets nothing | `compact`/`rail`/`lcd` and `side` props as they are ported |
| 2 | **Adaptation record and static fit.** Compiler emits the record; `module api`; `doctor --fit`; inspector provenance view. | M | compiler, doctor, LSP | none | `hardcoded_color…` as a standalone diagnostic |
| 3 | **Models** (R4, already next in the backlog). | S each | none | six domain models | duplicated tick, clamp, threshold, label code; `@mesh/volume-presentation` |
| 4 | **Pattern prototype, with a kill gate.** `mesh.patterns` in interface modules, `require("mesh.pattern.…")`, `provides.skins`, theme `skins`, the resolved table, default skins. Three patterns (`level`, `readout`, `indicator`), three views (volume, clock, battery), four languages (Material, Glass, Amber, Tapedeck). Exit criteria in §8. | L | graph, compiler, frontend runtime, theme compose | `@mesh/patterns-interface`, `@mesh/skins`, two skin packs | nothing until the gate passes |
| 5 | **Pattern semantics wrapper** and the other five patterns. | L | elements/accessibility, doctor | default skins | per-skin role and aria boilerplate |
| 6 | **Domain modules on patterns** (R5): `@mesh/audio`, `clock`, `power`, `workspaces`, `network`, `media`, each contributing one view to several regions. | M | named exports (R5) | ~12 domain modules | nine `*-widget` modules, their popovers, manifests, catalogs, approvals |
| 7 | **Language and palette axes.** `palette: true`, `palettes`, `shell.theme.palette`; Settings pickers; mark Nord, Gruvbox, Catppuccin, Tokyo Night as palettes. | M | theme compose, settings schema | four themes re-labelled; Settings › Appearance | per-palette copies of non-colour values, if any remain |
| 8 | **Look scope for `paired`.** Shell roots resolve from the paired language. | M | per-surface theme snapshot | art-directed shells drop ink tokens | `@mesh/crt-material`; ink halves of `--deck-*`, `--ledger-*` and similar |
| 9 | **Rebuild art-directed shells on skins**, one shell per commit with a headless gallery diff: Amber, Tapedeck, Phosphor first. Then standard shells onto region slots (R7). | L per shell | none | skin packs; chrome modules shrink | private cells, needles, ladders, clocks, workspace strips |
| 10 | **View swap.** `presents`, `compose.views`, theme `views` recommendation, the capability-subset check. | S–M | graph | none | `compose.slots.replace` uses that were really view swaps |
| 11 | **Overrides.** Overlay ops in the compiler and settings schema; `module eject` with merge base; `module diff --upstream`. | M | compiler, package engine | Settings per-placement controls | hand-edited whole-module forks made for one-line changes |
| 12 | **Forms and morph.** `morph` identity in the layout animator; `signals` on region contracts; `mesh.island.activity`; a reference island shell. Needs layout animation stage 3. | M–L | layout animator, extension points | island shell; media/audio/notifications contribute | the owner's Quickshell island config |
| 13 | **Measured fit and pre-download fit.** `headless-shell fit` and `matrix`; adaptation record in `bundle.json` and the index (needs R10, R12). | M | headless harness, package engine | none | manual gallery checks as the only cross-theme test |
| 14 | **Generated palettes** from a seed or the wallpaper. Optional. | S–M | theme foundation | Settings control | hand-made palette variants that differ only in hue |

Order. Steps 1–3 pay back at once and commit to nothing unusual; do them
first. Step 4 is the bet and has a gate. Steps 5, 6 and 9 are the payoff and
depend on the gate. Steps 7, 10, 11 are independent of the bet. Step 12 can
start after step 1.

Per the no-compatibility rule, renamed props and removed manifest fields are
rejected with a migration diagnostic, not aliased.

---

## 8. Risks, gates and measures

### Risks

| Risk | Why it is real | Mitigation |
| --- | --- | --- |
| **Patterns produce lowest-common-denominator UI** | Every abstract-UI system before this failed that way | Patterns are idiom-sized, optional per element, and skins are full components with their own markup. Arrangement never leaves the view. The gate below tests this on the three most art-directed shells before anything is committed. |
| **Pattern contract creep** | Every author wants one more field | Minor versions are additive with defaults; a `detail`/default slot is the escape; a new field needs two shipped views and two skins that use it. |
| **Too many concepts** | Tokens, context, patterns, skins, parts, variants, overlays, views, forks | One ladder (§3.10), one guide, and `doctor --fit` naming the rung to use. The author-facing surface is three things: tokens, `@context`, pattern tags. The rest is for shell authors and users. |
| **Disclosure inside skins gets complicated** | Popover, inline and morph are structurally different | It is the first exit criterion of the gate. Fallback position: disclosure moves to the view and skins declare `adjustsInline`. |
| **Skin accessibility** | ASCII and needle skins have no native control | Wrapper semantics from the contract (step 5); doctor check; headless semantic-tree assertions per skin. |
| **Late-bound skins cost performance** | Style resolution and mounting are hot | Table built at theme compose, read once at mount; context ids interned and part of the memo key. Measure mount cost and theme-switch time in the gate; record in the performance log with workload. |
| **Look scopes double theme memory** | Two snapshots per paired shell | Snapshots are immutable and shared; outgoing-profile surfaces already hold a second one. Measure before step 8. |
| **Fit becomes a stick to beat authors with** | Scores invite ranking | Reasons, not a bare number; `independent` is respected; fit is relative to the user's language, not a global grade. |
| **Churn in 88 UI modules** | The 2026-12-13 bulk redesign shows the cost | One domain and one shell per commit, each with a gallery diff; no bulk mechanical port. |

### Kill gate for the pattern bet (end of step 4)

Continue only if all hold; otherwise keep steps 1–3, 7, 10–12 and fall back to
views over models as the main reuse rung.

1. Volume, clock and battery under Glass, Amber, Tapedeck and Material are
   judged by the owner to be at least as good as today's private versions, in
   the headless contact sheet and on live Hyprland.
2. Each skin is under 80 lines; each view under 40.
3. The three views contain no language-specific rule.
4. A widget written after the skins (a fourth view, for example brightness)
   fits all four languages with zero edits to any skin.
5. Mount cost of a pattern instance is within noise of a direct component
   import, and a theme switch is no slower than today, measured with the
   existing gates.
6. Keyboard and screen-reader behaviour of the Amber cell skin equals the
   native slider's.

### Success measures

Baseline from `doctor --grain` on 2026-12-16.

| Measure | Now | Target |
| --- | ---: | ---: |
| UI lines in modules rooted by two or more compositions | 19% | over 50% |
| Single-shell UI modules | 50 (67% of lines) | under 30, under 35% of lines |
| Mean lines of a single-shell UI module | about 810 | under 300 |
| UI readers of a domain interface that go through its model | 0% | over 90% |
| Median public view size | n/a | under 60 lines |
| Median skin size; skins per art-directed language | n/a | under 60 lines; 4 to 8 |
| Public views with an adaptation record | 0 | all |
| Cells of (public views × shipped languages) reported "fits" | unknown | over 90%, none broken |
| Median capabilities of a surface module | 9.5 | under 4 |
| Time to make a new language reach all base widgets | a shell rewrite | a theme plus under 400 lines of skins |
| Profiles pinning a theme by hand | 25 of 28 | 0 |

`doctor --grain` and `headless-shell matrix` produce all of them, so the
numbers are a regression check, not a one-off.

---

## 9. Conventional and unconventional

**Conventional (known to work elsewhere; low risk).**

- Token contract with defaults; theme `extends`; declared parts; variant props;
  module-scoped styles (all shipped).
- Context as inherited environment values (SwiftUI Environment, Figma modes,
  Plasma `formFactor`).
- Headless models (Radix, React Aria; Qt Quick templates).
- Language and palette as separate axes (KDE colour schemes; VS Code).
- Generated palettes (Material You).
- Bundles, lockfile, static index (the rethink).

**Unconventional bets.**

| Bet | What is new | Why it is worth it |
| --- | --- | --- |
| **B1. Patterns and skins as a contract/provider pair** | The behaviour/visual split has only ever been applied to controls, and only with platform-owned style protocols. Here the idioms of a shell are contracts declared as data, and skins are third-party, downloadable, zero-capability modules chosen by the design language. | It is the only mechanism found that makes "this widget needs structural tweaking to fit" cost once per language instead of once per widget per shell. It reuses the interface/provider machinery and mental model MESH already has. |
| **B2. Negotiated design** | Ordered preferences with fallback chains for context values and skins, instead of closed enumerations. | Unknown values degrade instead of breaking, so languages and widgets can evolve independently and the platform does not own a taxonomy of styles. |
| **B3. Fit derived from compiler provenance, shown before download** | No ecosystem tells a user in advance how well a third-party widget will adapt to their look, or attributes a rendered value to the layer that set it. | It turns the author-versus-themer conflict into a to-do list with an owner, and makes fit a property people can select on. It is cheap: the compiler and theme registry already hold the data. |
| **B4. Semantics from the pattern wrapper** | Accessibility that cannot be lost by restyling, even by a skin made of text. | A free ecosystem of art-directed skins is otherwise an accessibility regression machine. |
| **B5. Look scopes** | Two design languages on screen at once, by declared scope, so an art-directed shell is a language applied to a region. | It deletes the token duplication `paired` needs today and makes third-party widgets take the shell's look inside the shell. |
| **B6. Anchored overlays plus single-file tracked eject** | User structural tweaks as data on declared names, and ownership of one file with an update path. | Ownership without drift; the gap between "restyle a part" and "fork the module" is where users currently give up or copy. |
| **B7. Morph identity with form context** | One component instance for all representations, morphing by shared-element identity. | An island shell falls out of existing widgets instead of needing island-specific ones. |

B1 is the large one and has a gate. B2, B3 and B6 are each worth doing even if
B1 fails.

---

## 10. Open questions for the owner

1. **Take the pattern bet (B1)?** **Recommend yes, through the step 4 gate.**
   It is the only proposal here that addresses "sometimes the theme is not
   enough" at N + M cost. The gate bounds the loss to about two weeks.
2. **Names.** *Pattern* and *skin*; alternatives *idiom*/*style*,
   *role*/*rendering*. **Recommend pattern and skin**: "style" already means
   CSS and "role" means accessibility role.
3. **First pattern set.** Eight in §3.3. **Recommend shipping three in step 4**
   (`level`, `readout`, `indicator`) and adding the rest only as ports demand
   them.
4. **Where does disclosure live: the skin or the view?** **Recommend the skin**
   (§3.3), verified by the gate; fall back to the view if skins grow past the
   size limit.
5. **Context keys.** Six in §3.2. Is `glyphs` wanted as a key, or should
   text-versus-icon be left to skins alone? **Recommend keeping it**: raw-element
   widgets can honour it in two CSS rules without adopting patterns.
6. **Language and palette as two user-facing axes?** **Recommend yes**, with
   art-directed languages restricting palettes to their own. Alternative: keep
   one picker and treat palettes as ordinary themes that extend a language
   (today's behaviour); simpler, but "Amber in green" then needs a theme per
   pair.
7. **`paired` as a look scope (B5)?** **Recommend yes, after measuring** the
   second snapshot's memory and confirming per-surface theme resolution
   generalizes. Alternative: keep module-token ink and accept the duplication.
8. **May a theme recommend views, not only skins?** **Recommend yes, advisory
   only, and only when the capability-subset rule passes**, so selecting a
   theme can never raise a prompt.
9. **Overlay op set.** `hide`, `order`, `skin`, `props`, `text`, `icon`.
   **Recommend exactly these**; anything needing markup is an eject. `order`
   needs CSS `order` or a compiler reorder (neither verified as shipped).
10. **Is fit shown as a number?** **Recommend a class** ("fits", "fits with
    gaps", "plain", "independent") **plus the reasons**, with the ratio only in
    CLI output.
11. **Do default skins live in `@mesh/base` or in core?** **Recommend
    `@mesh/base`**: replaceable, no hidden privilege, and a missing base is
    already a broken install.
12. **Sound.** A sound pack as a resource chain behind `mesh.sounds`, selected
    by a language's `recommends`. **Recommend deferring**; it shares nothing
    with the mechanisms here except the recommendation list.
13. **Generated palettes.** **Recommend last**; attractive, but it does not
    reduce duplicated UI code, which is the problem measured in §8.
14. **How strict is "skins hold no capabilities"?** A skin that animates needs
    timers (no capability) and may want `locale.read` for number formatting.
    **Recommend allowing only `theme.read` and `locale.read`**, and passing
    preformatted strings in pattern props wherever possible.

---

## 11. Method and limits

- Read in full: `AGENTS.md`, spec 00 and 03, the two 2026-12-16 notes, the
  architecture overview, the knowledge note. Read in part: spec 04 (§1–§8,
  §12.2), spec 01 (§3.1–§3.2, §4.3, §5.2), spec 08 (§1, §1.1, §5),
  `mesh-syntax.md` (slots, parts, directives, style block). Not read:
  `elements.md`, spec 02, the rest of 01.
- Modules inspected: `volume-widget`, `amber-status`, `tapedeck-deck`,
  `phosphor-rail/volume`, the Amber CRT and Tapedeck compositions, the Amber
  CRT theme, `volume-presentation`. Line counts quoted for today's volume
  implementations are estimates from those files.
- `mesh-shell doctor --grain` was run from the release binary on 2026-12-16;
  §8's baselines come from it and from the rethink's §1.
- Not verified against the Rust code: whether theme snapshots can be scoped per
  surface in steady state (step 8); whether a component can pass child content
  into a named slot of an imported component (needed for `detail`); whether
  `text-transform` and flex `order` exist (not listed in `css-coverage.md`);
  whether contribution manifests can be validated for an empty capability set
  at install; the real cost of remounting pattern instances on a theme switch.
  Each step that depends on one starts by checking it.
- Prior-art comparisons are from general knowledge. Nothing was built or run
  beyond the grain report.

# Module system rethink: grain, shared components, bundles and shell distribution

**Status:** review, 2026-12-16. Nothing implemented. Read-only analysis of the
tree at `7b79ac26`; no code, module or spec was changed. This note needs a
backlog line linking to it before it counts as open work.

**Scope:** how modules should be grained and grouped, how one set of
components serves many layouts and themes, how modules import each other, and
how whole shells are packaged, downloaded, updated and shared.

**Short answer.** The manifest model in [00](../../../docs/spec/00-philosophy.md)
and [01](../../../docs/spec/01-module-system.md) is sound and most of the needed
machinery is shipped (kinds, contracts, compositions with `extends`, profiles as
deltas, customizable slots, style parts, token families, `mesh.lock`, tracked
forks, detached signatures). The tree is disorganized for three other reasons:

1. There is no level **above** the module. 212 modules sit in one flat scope
   with no grouping, ownership, shared version or distribution unit.
2. There is no reuse level **between** "use the widget as is" and "write your
   own module", so every shell rewrote its clock, volume, battery and
   workspaces inside a private monolith.
3. Shells carry machine wiring (provider bindings) and their own theme, so
   layout, theme and host are tied together in practice although the spec
   separates them.

The recommendation is to keep the module as the unit of identity, capability and
dependency, add a **bundle** as the unit of distribution and versioning, add a
**reuse ladder** (tokens → parts → variants → headless model → fork) with a rule
for which rung to use, and move host wiring out of shells.

---

## 1. Current state

Counts come from scripts over `modules/**/module.json` and `config/` on
2026-12-16. Grep-based counts are heuristics and are marked as such.

### 1.1 Inventory

| Kind | Modules | Median files | Lines (all text) | Notes |
| --- | ---: | ---: | ---: | --- |
| `ui` | 87 | 4 | 58,795 | 14 have two files or fewer |
| `theme` | 31 | 2 | 18,824 | |
| `interface` | 30 | 1 | 2,148 | every one is a single `module.json` |
| `backend` | 30 | 2 | 9,002 | |
| `composition` | 28 | 1 | 3,061 | |
| `library` | 4 | 2 | 425 | |
| `icon-pack` | 2 | — | 4,454 | |
| **Total** | **212** | | | |

- Every module is in the `@mesh` scope. 169 of 212 are at version `0.1.0`;
  versions carry no information today.
- `config/profiles/` holds 28 profiles, one per composition; all 28 use `from`.
- Directory layout is `modules/<kind>/<name>`. A shell family (Zenith: one
  composition, five UI modules, one theme) is spread over three directories and
  is recognizable only by name prefix.

### 1.2 The UI layer is both too granular and too monolithic

Granular end:

- Nine `*-widget` modules (1,663 lines in total, about 185 each) are imported by
  exactly one module, `@mesh/navigation-bar`
  (`modules/frontend/navigation-bar/module.json`). Each carries its own manifest,
  i18n catalogs and capability approval.
- 30 interface modules are one file each; `@mesh/settings` lists 14 of them as
  module dependencies one by one.

Monolithic end:

- 50 of 87 UI modules are rooted by exactly one composition. They hold 40,030 of
  the 58,795 UI lines (68%). Modules rooted by two or more compositions hold
  11,556 lines, and 6,725 of those are `@mesh/settings`.
- Those single-shell roots request a median of 9.5 capabilities and up to 24.
  `config/module.json` carries 112 `capabilityApprovals` entries. A capability
  review of a module that asks for wm, media, audio, power, network, session and
  apps control at once says little.
- Only two UI modules host customizable slots (`@mesh/navigation-bar`,
  `@mesh/settings`), and only one composition (`@mesh/desk`) places `nodeSlots`.
  The shipped region model ([03 §2.1](../../../docs/spec/03-components.md)) is
  used by one shell of 28.

The middle is empty. Cross-module component imports by UI modules:

| Imported module | Importers |
| --- | ---: |
| `@mesh/profile-switcher` | 23 |
| `@mesh/app-launcher` | 18 |
| `@mesh/glass-material` (token family) | 14 |
| `@mesh/crt-material`, `@mesh/volume-presentation` | 6 each |
| every other UI module | 3 or fewer |

Domain presentation logic is duplicated instead (grep heuristics over
`modules/frontend`, upper bounds):

| Domain | Evidence | UI modules |
| --- | --- | ---: |
| Clock | `os.date` / `mesh.locale.format*` | 45 |
| Audio | declares `mesh.audio` | 27 |
| Power / battery | declares `mesh.power` | 28 |
| Workspaces | declares `mesh.wm` | 26 |
| Media | declares `mesh.media` | 31 |
| Network | declares `mesh.network` | 23 |

Concrete case, the clock. `@mesh/clock-widget`
(`modules/frontend/clock-widget/src/main.mesh`) ticks once a minute and renders
time over date. `@mesh/glass-bar` has a private
`src/components/clock.mesh` with its own tick, its own 24-hour preference read
from the Settings namespace, and three boolean props (`compact`, `rail`, `lcd`)
selecting three layouts. `@mesh/zenith-bar` has a third tick and a stacked
hour/minute layout in `src/main.mesh`. None can use another, because the only
shared thing on offer is a finished widget whose markup does not fit.

### 1.3 Compositions repeat host wiring

- 26 of 28 compositions list `compose.providers`; there are 16 distinct blocks
  and 6 distinct `backgroundServices` blocks.
- Across all of them, 20 of the 21 bound interfaces name the only installed
  provider. Only `mesh.audio` has two implementers. The shipped sole-provider
  inference ([01 §5](../../../docs/spec/01-module-system.md)) would make the same
  choice. (Not verified: whether an explicit binding also seeds activation of a
  provider that no active component requires.)
- 22 compositions bind `mesh.wm` to `@mesh/hyprland-wm`. A downloaded shell
  written this way names the author's compositor.
- Only two compositions use `extends` (`bubblegum-desktop`,
  `liquid-glass-desktop`, both over `@mesh/glass`). `bubblegum-desktop` is the
  best example in the tree of the intended model: 60 lines that re-anchor the
  bar, flip two layout props and recommend a theme.

### 1.4 Themes are tied one-to-one to shells

- 31 themes for 28 compositions. 25 of 28 profiles pin `shell.theme.active`, so
  "the theme follows the user"
  ([04 §1](../../../docs/spec/04-styling.md)) rarely applies in practice.
- Themes repeat their base. `nord/theme.css` and `gruvbox-dark/theme.css` are
  411 lines each and differ in 4 unique lines once colour literals are masked.
  There is no theme inheritance.
- `@module "@mesh/glass-material"` appears in 31 of 31 themes, and 14 UI
  modules (including `@mesh/settings`, `@mesh/app-launcher` and
  `@mesh/debug-inspector`) use the family. It is a contract extension in all
  but name. `@mesh/glass-wallpaper` is tuned by 18 themes.
- The stable styling surface is barely declared: 2 UI modules expose `part=`
  names, 32 have a `<props>` block, 31 declare module tokens.

### 1.5 Friction recorded by authors

From `.planning/log/2026-12.md`:

- **Imported styles leaked** (2026-12-14, "Imported component styles stay on
  their own module's nodes"): `@mesh/profile-menu`'s `.status` rule capped
  glass-bar's status row and pushed the control button off a 1920 px bar. Fixed
  with module-scoped rule matching.
- **`prop()` resolved to nothing in imported components** (2026-12-14 and
  2026-12-15 entries); fixed in two passes.
- **Restyling a shared component per shell had no clean route** (2026-12-15,
  "Profile menu styling hooks" and "Profile menu per shell"): nine colour props
  were added to `@mesh/profile-menu`, forwarded as `menu_*` through
  `@mesh/profile-switcher`, and Bubblegum set them in composition settings
  "because `glass-bar` is shared with Glass". `expose = false` props turned out
  to be unsettable by a parent; module tokens passed as prop values did not
  resolve until author-scoped token rewriting landed.
- **Thirteen profiles each got their own composition and art style in one
  day** (2026-12-13), which is where most single-shell monoliths come from.
- **Token contracts broke after the redesigns** (2026-12-13): two themes lacked
  a `@mesh/glass-material` block, so Glass modules drew translucent fills with
  no blur under them.
- **One unapproved capability unmounted a bar** (2026-12-15: `@mesh/orbit-bar`
  gained `locale.read` in its manifest but not in `capabilityApprovals`).
- **A module with conflict markers blanked every profile importing it**
  (project lessons, 2026-12-14), later bounded by per-module isolation.

Every one of these is a cost of crossing a module boundary. Authors responded
rationally: they stopped crossing boundaries and wrote monoliths.

### 1.6 Distribution

[02](../../../docs/spec/02-installation.md) ships path and Git install of **one
module per source**, `mesh.lock` v3, update/rollback, tracked forks and detached
signatures. `mesh.uses.sources` exists in the composition schema; no shipped
composition uses it. A shell needs 5–15 modules plus a theme, so today it would
take that many repositories or manual copying. There is no `mesh.lock` or
`.mesh-store` in the development checkout; the shipped tree is unmanaged source.

---

## 2. What mature systems do

| System | Unit of code | Unit of distribution | Layout vs look | Lesson for MESH |
| --- | --- | --- | --- | --- |
| KDE Plasma | Plasmoid, with compact and full representations and a `formFactor` from its container | KPackage; a Global Theme bundles layout, Plasma style, colours, icons | Separate, individually selectable; Global Theme applies them together | One widget serves panel, desktop and popup because the container tells it its form factor. A "global theme" is a bundle of orthogonal choices, each still changeable. |
| GNOME Shell | Extension that patches shell internals; CSS themes that select internal class names | One extension per zip | Mixed | Reaching into internals breaks on every release. Only declared hooks can be stable. |
| Qt Quick Controls | Control with a behaviour API; styles supply the visuals | QML module (`qmldir`), singletons, versioned imports | A style replaces the template of every control; the behaviour stays | The "headless" split: logic and semantics in one place, markup supplied per style. |
| VS Code | Extension with typed `contributes` points; activation events | `.vsix`; an **extension pack** is an extension that only lists others; themes are contributions | Themes are data only (colour tokens) | Themes cannot run code or change structure, so any theme works with any extension. Packs give grouping without a new kind. |
| Home Assistant | Integration per domain (bundles its entities, config flow, services) | Integration directory; HACS is an index of Git repositories | Dashboards (cards) and themes are separate from integrations | Domain-level grouping is the grain users reason about. A static index of repositories is enough for a community catalogue. |
| Waybar / eww / AGS / Quickshell | One user config | Dotfiles repository | None; everything is in one config | Fast to start, impossible to share parts. This is where MESH's per-shell monoliths ended up. |
| Cargo / npm workspaces | Crate / package | Workspace in one repository; lockfile; `[patch]`; features | — | Many small units stay manageable when a workspace gives them one version, one lockfile and one repository. Private members are not API. |
| Nix flakes | Derivation | Flake with pinned inputs | — | Content-addressed, read-only installs with a lock; user edits live in an overlay, never in the store. |

What keeps these systems out of both ditches:

1. **Two levels, not one.** A small unit for code and identity, a larger one
   for shipping and versioning (crate/workspace, plasmoid/global theme,
   extension/pack).
2. **A small, declared public surface.** Everything else is private and free to
   change.
3. **Look is data against a contract.** Themes set tokens and declared parts;
   they never patch structure.
4. **The container tells the content its context** (form factor), so content
   adapts instead of being forked.
5. **Behaviour is reusable without the markup.**
6. **Domain is the grouping people understand** ("audio", "network"), not
   technical role.

MESH already has 2 and 3 as mechanisms. It lacks 1, 4 and 5, and its directory
layout contradicts 6.

---

## 3. Principles and unit taxonomy

### 3.1 Four levels

| Level | Unit | Owns | Changes here |
| --- | --- | --- | --- |
| Platform | Rust core | Elements, contracts transport, capabilities, transactions | none |
| **Bundle** (new) | A directory or repository holding several modules and one `bundle.json` | Distribution, one version, one lock record, one signature, one capability review, scope ownership | new |
| Module | `module.json` | Identity, kind, dependencies, capability grant, swap point, settings namespace | unchanged; `private` gains meaning |
| Component | `.mesh` file | Markup, script, style; public only when exported | named exports added |

A bundle is not a module kind and has no role in the graph. The graph still
resolves modules. A bundle answers "what did I install, from where, at which
version, signed by whom", which no module can answer for a 12-module shell.

The term: [01 §1](../../../docs/spec/01-module-system.md) retires *package* as a
synonym for module, so this note uses **bundle**. See open question 1.

### 3.2 Vocabulary

This keeps [00 §3](../../../docs/spec/00-philosophy.md) and adds roles. Roles are
conventions checked by doctor, not kinds.

| Term | Meaning | Kind |
| --- | --- | --- |
| Component | A `.mesh` unit. | — |
| Widget | A domain-bound component with no placement of its own, built to be embedded in a region (clock, volume, workspaces). | `ui`, no `mesh.surface` |
| Surface module | A component with default placement that mainly arranges regions (bar, dock, dashboard, rail). | `ui` with `mesh.surface` |
| App | A self-contained surface with its own flow (Settings, launcher, lock screen, inspector). | `ui` with `mesh.surface` |
| Model | A headless script library exposing a domain's presentation state (clock parts, volume icon and label, workspace list). | library export |
| Shell | A composition plus the private surface modules it needs. What a user downloads and switches to. | `composition` |
| Host preset | A composition holding only provider bindings and background services for one environment (Hyprland + PipeWire + NetworkManager). | `composition` |
| Bundle | The distribution unit containing any of the above. | — |

No `widget`, `shell` or `bundle` kind is added. [01 §3.2](../../../docs/spec/01-module-system.md)
already merged `frontend` and `component` into `ui` and rejected a mixed
resource-pack kind for good reasons; the same reasoning applies here.

### 3.3 The grain rule

**A thing is its own module only if at least one holds:**

1. **Swap point.** A user or composition chooses between it and an alternative
   (a provider, a theme, a bar, an icon pack).
2. **Capability boundary.** It needs a different grant set from its neighbours.
3. **Reuse across bundles.** Two or more bundles depend on it.
4. **Contract.** It is an interface that both sides must depend on.

Otherwise it is a private component or file inside an existing module.

**A module is too big if either holds:**

1. It reimplements presentation logic that a public model already provides.
2. It spans several capability domains *and* its parts are useful separately.
   A bar that only arranges widgets needs `shell.surface` and little else; a
   bar that requests 15 service capabilities is doing the widgets' work.

Applied to today's tree:

| Today | Verdict | Why |
| --- | --- | --- |
| 30 one-file interface modules | Keep as modules, regroup by domain | Rule 4. The count is fine; the flat directory is not. |
| 30 backends | Keep | Rules 1 and 2. |
| 9 `*-widget` modules + `audio-popover`, `language-popover`, `theme-selector`, `quick-settings` | Merge by domain (§3.4) | Same domain and grants; split only by file today. |
| 50 single-shell UI roots | Keep as **private** surface modules, but strip domain logic out of them | They are legitimately shell-specific chrome; their clocks and volume sliders are not. |
| `@mesh/profile-menu` + `@mesh/profile-switcher` | Merge | 23 modules import the switcher; only two import the menu directly. |
| 28 compositions | Keep; shrink | Rule 1. |
| 4 proof/test surfaces (`blur-test`, `opacity-test`, `text-selection-proof`, `touch-gesture-proof`) | Move to a dev-fixtures bundle | They are listed in `disabled` in `config/module.json` today. |

### 3.4 Domain kits

Group by domain, the way Home Assistant groups by integration. A domain kit is
a directory convention inside a bundle, not a new concept:

```text
bundles/base/domains/audio/
  interface/            @mesh/audio-interface     kind: interface   (contract)
  ui/                   @mesh/audio               kind: ui          (widgets + model)
    module.json
    src/main.mesh         default export: the volume widget
    src/popover.mesh      named export "popover"
    src/mixer.mesh        named export "mixer"
    src/settings.mesh     contribution to mesh.settings.page
    lib/model.luau        library export "model"
bundles/host-hyprland/providers/
  pipewire-audio/       @mesh/pipewire-audio      kind: backend
```

- One UI module per domain holds every standard view of that domain. They share
  one capability set (`service.audio.read`, `service.audio.control`), so merging
  them does not widen any grant.
- Do **not** merge domains into one `@mesh/widgets` module. That would give the
  clock the union of every widget's grants and make capability review useless.
- Providers stay separate modules and live with the host preset, not with the
  domain, because they are the swap point and they hold host capabilities.

Expected result for the base set: about 12 domain UI modules replacing about 20
widget, popover and presentation modules.

### 3.5 Naming

- `@scope/name`, as shipped. The scope is the publisher; a bundle owns one
  scope prefix (§5.2).
- Domain UI module: `@mesh/<domain>` (`@mesh/audio`, `@mesh/clock`,
  `@mesh/workspaces`). Interface module: `@mesh/<domain>-interface` (shipped
  convention). Contract name: `mesh.<domain>` (shipped).
- Provider: `@scope/<mechanism>-<domain>` (`@mesh/pipewire-audio`, shipped).
- Shell: the composition takes the bundle's name (`@alice/zenith`); its private
  modules are `@alice/zenith-<part>`. Drop the `-desktop` suffix; it carries no
  information.
- Theme: `@scope/<name>`. When shell and theme share a name, the composition
  wins and the theme becomes `@scope/<name>-theme`.

### 3.6 Versioning

- A bundle has one version. Member modules inherit it unless they state their
  own (the Cargo `version.workspace = true` idea). This replaces 169
  meaningless `0.1.0` values with one number per bundle that someone maintains.
- **Public** modules follow semver over their declared surface: `<props>` with
  `expose` true, named exports, declared tokens, `part` names, slot names and
  contracts, extension-point contributions. A new `mesh-shell module api
  <id>` prints that surface, and `api diff` compares two versions and names the
  required bump.
- **Private** modules have no compatibility obligation.
- Interfaces keep the rule in
  [01 §4.1](../../../docs/spec/01-module-system.md): a breaking change takes a new
  contract name.
- One version of a module id per installation (§5.3).

### 3.7 What ships with the core

| Bundle | Contents | Installed by default |
| --- | --- | --- |
| `@mesh/base` | All interface modules; domain UI modules; Settings, lock screen, launcher, keybind help, profile switcher; the generic panel and dock; one base theme; the default icon pack; the `desk` reference shell | yes |
| `@mesh/host-hyprland` (and later `host-sway`, `host-niri`, `host-generic`) | Providers and a host preset composition | the one doctor detects |
| `@mesh/devtools` | Inspector, composition editor, proof surfaces | optional |
| Shell bundles (`@mesh/glass`, `@mesh/zenith`, …) | One composition, its private surfaces, its theme | two or three reference shells; the rest are a gallery |

Shipped modules keep no hidden privilege
([00 §2](../../../docs/spec/00-philosophy.md)); `@mesh/base` is replaceable piece
by piece.

---

## 4. Same components across layouts and themes

### 4.1 Three independent axes

| Axis | Decided by | Mechanism |
| --- | --- | --- |
| **Host**: which providers serve the contracts | The machine | Host preset + root graph; sole-provider inference |
| **Layout**: which surfaces exist, where, and what fills their regions | The shell (composition) and the user's profile deltas | `compose.roots`, `surface`, `nodeSlots`, variant props |
| **Look**: colours, shape, material, motion, type | The theme and the user's token overrides | Contract tokens, element rules, control parts, module tokens, style parts |

Today a shell fixes all three. The target is that any two can change without
touching the third, with one honest exception (§4.6).

### 4.2 The reuse ladder

Each rung is more expensive and less portable than the one above. Use the
highest rung that works.

| Rung | What the shell or theme does | What the widget must declare | Shipped? |
| --- | --- | --- | --- |
| 0. Contract tokens | Nothing; the widget reads `--color-*`, `--radius-*`, `--spacing-*` | Nothing | yes |
| 1. Module tokens and parts | Theme sets `--clock-time-size` or styles `::part(time)` | `mesh.theme.tokens`, `part="time"` | yes ([04 §4, §4.4](../../../docs/spec/04-styling.md)); parts in theme `@module` blocks need confirming |
| 2. Variant props | Shell places `<Clock layout="stacked" seconds={true}/>` or sets props in `nodeSlots` | Enumerated `<props>` | yes |
| 3. Slot context | Nothing; the region tells the widget it is in a vertical, compact container | Styles keyed on context | **new** (§4.4) |
| 4. Headless model | Shell writes its own markup over `require("@mesh/clock/model")` | Library export | mechanism shipped (`@mesh/volume-presentation` is the precedent); convention **new** |
| 5. Tracked fork | `mesh-shell module fork` | Nothing | yes ([02 §4.1](../../../docs/spec/02-installation.md)) |

Rung 4 is the missing piece that explains §1.2. An amber terminal that draws a
volume meter from box-drawing characters will never be a variant of the
standard volume widget, and it should not have to be. It should still not
contain its own copy of volume normalization, icon thresholds, mute handling,
optimistic updates and accessible labels. Qt Quick Controls made the same
split: behaviour in the control, visuals in the style.

A model:

- is a Luau library exported by the domain UI module (open question 5);
- returns reactive presentation state and actions, never markup;
- holds no capabilities. The importing module still declares the interface and
  capability itself ([00 §7](../../../docs/spec/00-philosophy.md): importing
  code grants nothing);
- owns formatting, thresholds, labels and accessible names, so that a locale or
  contract change is fixed once.

### 4.3 Worked example: one clock, three shells, three themes

The module:

```json
{
  "name": "@mesh/clock",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "ui",
    "entry": "src/main.mesh",
    "uses": { "capabilities": ["locale.read"] },
    "provides": {
      "components": { "calendar": { "entry": "src/calendar.mesh" } },
      "libraries":  { "model":    { "entry": "lib/model.luau" } },
      "extensionPoints": {
        "mesh.panel.item":     [{ "id": "clock", "entry": "src/main.mesh" }],
        "mesh.desktop.widget": [{ "id": "clock", "entry": "src/main.mesh",
                                  "props": { "layout": "face" } }]
      }
    },
    "theme": {
      "tokens": {
        "clock.time.size":   "var(--typography-title-size)",
        "clock.time.weight": "var(--typography-title-weight)",
        "clock.date.color":  "var(--color-on-surface-variant)"
      }
    }
  }
}
```

```html
<!-- @mesh/clock  src/main.mesh -->
<props>
{
    layout  = { type = "enum", options = {"inline", "stacked", "face"}, default = "inline" },
    seconds = { type = "bool", default = false },
    date    = { type = "enum", options = {"none", "short", "full"}, default = "short" },
}
</props>

<template>
  <button class="clock" class:stacked={props.layout == "stacked"} part="frame"
          aria-label={clock.label}>
    <text part="time" font-features="tnum">{clock.time}</text>
    {#if props.date ~= "none"}
      <text part="date">{clock.date}</text>
    {/if}
  </button>
</template>

<script lang="luau">
local model = require("@mesh/clock/model")
clock = model.new({ seconds = props.seconds, date = props.date })
</script>
```

**Shell A, Desk (standard bar, rung 0–2).** The composition places the widget
in a region and sets nothing else:

```json
"nodeSlots": {
  "@mesh/panel#top": {
    "center": { "nodes": [{ "id": "clock", "use": "@mesh/clock:clock" }] }
  }
}
```

**Shell B, Zenith (vertical bar, rungs 2–3).** Same widget, stacked, in a
vertical region. No private clock:

```json
"nodeSlots": {
  "@mesh/zenith-bar#default": {
    "end": { "nodes": [{ "id": "clock", "use": "@mesh/clock:clock",
                         "props": { "layout": "stacked", "date": "none" } }] }
  }
}
```

**Shell C, Amber CRT (art-directed, rung 4).** Own markup, shared logic:

```html
<!-- @mesh/amber-status  src/main.mesh (private to the shell bundle) -->
<template>
  <text class="crt-clock">{"[" .. clock.hours .. ":" .. clock.minutes .. "]"}</text>
</template>
<script lang="luau">
local model = require("@mesh/clock/model")
clock = model.new({ seconds = false })
</script>
```

**Three themes**, none of which names a shell:

```css
/* @mesh/material: sets nothing for the clock; contract roles are enough. */

/* @mesh/nord: a palette over the base theme (§4.5). */
:root { --color-primary: #88C0D0; --color-surface: #2E3440; }

/* @mesh/tapedeck: tunes the declared hooks only. */
@module "@mesh/clock" {
  :root { --clock-time-size: 22px; --clock-time-weight: 700; }
  ::part(frame) { border-radius: 0; }
}
```

Nine combinations, one clock implementation, one place where the 24-hour
preference, the minute tick and the accessible label live. Today the same
matrix needs three clock implementations and cannot mix them.

### 4.4 Regions and slot context

The shipped model ([01 §4.3](../../../docs/spec/01-module-system.md),
[03 §2.1](../../../docs/spec/03-components.md)) is the right one: a surface
module declares named customizable slots against a versioned UI contract;
compositions and profiles fill them with `nodeSlots`; contributions run with
their own module's grants. Three additions make it usable by more than one bar.

**A small standard set of region contracts** in `@mesh/shell-ui-interface`, so a
widget written once fits every shell's regions:

| Contract | Region | Typical host |
| --- | --- | --- |
| `mesh.panel.item` (today `mesh.navigation.item`) | A cell in a bar or rail | bars, rails, docks |
| `mesh.panel.popover` | The panel a bar item opens | bars |
| `mesh.dashboard.card` | A tile in a dashboard or control center | dashboards, quick settings |
| `mesh.desktop.widget` | A free-placed desktop widget | widget boards |
| `mesh.overlay.osd` | A transient level indicator | OSD surfaces |
| `mesh.settings.page` | A Settings page (shipped) | Settings |

A domain UI module contributes to several of them from one module, as the clock
above does. This is Plasma's compact and full representation.

**Slot context.** The contract gains a `context` section the host fills and the
contribution reads; today contract `props` only flow from contribution to host.

```json
"extensionPoints": {
  "mesh.panel.item": {
    "version": "1.1",
    "multiple": true,
    "context": {
      "orientation": "enum(horizontal, vertical)",
      "density":     "enum(compact, regular, spacious)",
      "edge":        "enum(top, bottom, left, right, none)"
    }
  }
}
```

The host sets it on the slot (`<slot name="end" … orientation="vertical"/>`),
and the contribution reads it as `slot.orientation` in script and as a style
condition. A widget then lays itself out for a side rail without the shell
passing a `rail` prop to every widget, which is what `glass-bar`'s private
clock does today with `compact`, `rail` and `lcd`.

**Composition defaults for variants.** `nodeSlots[].props` already carries
literal public prop overrides per placement. That is the per-shell override
channel; shells should use it instead of global `settings.<module>.props`,
which Bubblegum had to use because the bar it shares with Glass exposes no
slots.

### 4.5 What a theme may and may not change

| A theme may | Through | Stability |
| --- | --- | --- |
| Set contract tokens, per mode | `:root` | stable (versioned contract) |
| Style element types and their states | `button {}`, `button:hover {}` | stable |
| Style native control parts | `slider::thumb {}` | stable |
| Set a module's or family's declared tokens | `@module "@x/y" { :root { --t: v } }` | stable (public API of that module) |
| Style a module's declared parts | `@module "@x/y" { ::part(frame) {} }` | stable; confirm or add (open question 8) |
| Recommend fonts, icons and a composition | `recommends` (shipped) | advisory |

| A theme may not | Why |
| --- | --- |
| Select by class or id inside a module | Internals change in any release. Today a warning (`theme_styles_component_internals`); make it an error for themes in a published bundle. |
| Add, remove or reorder components; change placement | That is layout; it belongs to the composition. |
| Set behavioural props | Props are the composition's and the user's channel. A theme that needs a different structure is asking for a variant. |
| Run script, bind providers, request capabilities | A theme is data. This is what lets any theme load safely. |
| Replace the interaction contract of an element | [00 §4](../../../docs/spec/00-philosophy.md). |

Two changes shrink themes and remove the hidden coupling found in §1.4:

1. **Theme inheritance.** A theme contribution may name a parent; it then
   supplies only what differs.

   ```json
   "themes": [{
     "id": "nord", "label": "Nord", "tokenContract": "1.1",
     "extends": "@mesh/base-theme:base",
     "modes": { "dark": "dark.css" }
   }]
   ```

   Single parent, cycles rejected, parent's `@module` blocks inherited and
   overridable. Nord, Gruvbox, Catppuccin and Tokyo Night become palettes of
   about 40 lines each instead of 411. No separate "palette" kind is needed.

2. **Promote the material family into the contract.** `@mesh/glass-material`
   is tuned by every theme and used by base apps, and a theme that forgot its
   block broke Glass modules (§1.5).
   [04 §4.1](../../../docs/spec/04-styling.md) already says a widely shared
   family is a candidate for a contract minor version. Add a `material` (or
   `surface`) group to token contract 1.2 with the tiers the family defines
   (pill, card, dock, panel, control fills and borders), each with a contract
   default that degrades to an opaque fill. Themes that want glass set the
   backdrop values; themes that do not are correct by construction.

### 4.6 Standard shells and art-directed shells

Two kinds of shell exist in the tree and should be named, because the answer
to "does the theme follow the user or the shell" differs between them.

- **Standard shells** (Desk, Material, Glass, Zenith, Orbit, Halo) are layouts.
  Any theme should work. The composition recommends a theme; the user's choice
  wins. This is the shipped rule in
  [01 §5.2](../../../docs/spec/01-module-system.md).
- **Art-directed shells** (Amber CRT, Phosphor, Tapedeck, Ledger, Paper, Folio)
  are a layout and a look designed as one piece. Under another theme they are
  merely legible, not what the author made.

Recommendation: let a composition state the relationship instead of every
profile pinning by hand (25 of 28 do today).

```json
"compose": {
  "resources": { "theme": "@mesh/tapedeck-theme", "themeBinding": "paired" }
}
```

- `"recommended"` (default): today's behaviour.
- `"paired"`: a profile created from this composition starts with the theme
  pinned in its own settings, exactly as a hand-written pin does now. Settings
  shows the pin and offers to release it.

This **changes** the sentence "a composition recommends a theme; it never sets
one". The argument for the change: the invariant worth keeping is that the
*user's explicit choice* always wins and is visible, and a `paired` binding
preserves that. It only replaces a hand-written pin in 25 profile files with a
declared default. See open question 4.

### 4.7 Per-shell overrides, in order of preference

1. `nodeSlots[].props` for a placement.
2. `compose.settings.<module#instance>.props` for a root instance.
3. `compose.roots.<instance>.surface` for placement.
4. A recommended or paired theme for look.
5. `extends` another shell and state deltas (`bubblegum-desktop` is the model).
6. A private surface module in the shell's bundle.
7. A tracked fork of a shared module.

A shell bundle should never need to copy a shared module's source.

### 4.8 Migration path for the per-shell bars

The `*-bar`, `*-workspace`, `*-rail` and `*-shelf` modules are not all the same
problem, so they do not get the same treatment.

| Class | Examples | Treatment |
| --- | --- | --- |
| Thin arrangement | `orbit-bar` (187 lines), `navigation-bar` (249), `meridian-ribbon` (124), `halo-orb` (149) | Replace with the generic `@mesh/panel` plus `nodeSlots`, a surface override and a theme. The module is deleted. |
| Chrome with embedded domain widgets | `zenith-bar` (887), `prism-shelf` (458), `workbench-shelf` (653), `spool-strip` (845) | Keep the module as private chrome; replace its clock, workspaces, status and volume with shared widgets in declared slots. It shrinks to layout and art. |
| Large monolith with panels | `glass-bar` (2,757 lines, 11 private components) | Keep the bar chrome. Move `control-center`, `notification-center`, `music-panel`, `weather` and `recorder` out as contributions to `mesh.panel.popover` and `mesh.dashboard.card` in their domain modules. Its `desktop_layout` prop (islands, rail, taskbar) becomes three small compositions over the same parts. |
| Art-directed surface | `amber-tube`, `phosphor-scope`, `ledger-workspace`, `folio-spread` | Keep the markup. Replace domain logic with models (rung 4). Capability lists stay; duplicated logic goes. |

Order matters: models first (they help every class and break nothing), then
widgets in slots, then deleting thin bars.

---

## 5. Importing modules

### 5.1 Dependency declaration

Keep `mesh.uses` as shipped: `modules`, `interfaces`, `optionalInterfaces`,
`resources`, `capabilities`, `binaries`. Two rules tighten it:

- **Every cross-module `require` must have a matching `uses.modules` entry**,
  checked statically. (Not verified here whether the catalog enforces this
  today; if it does, keep it.)
- **A UI module depends on contracts, not on interface modules by id.**
  `@mesh/settings` lists 14 `*-interface` modules under `uses.modules` in
  addition to the contracts. The contract name should be enough; the graph
  already knows which module declares it.

### 5.2 Public surface of a module

One default export, shipped. Add named exports so a domain module can offer
several components without becoming several modules:

```json
"provides": {
  "components": { "popover": { "entry": "src/popover.mesh" },
                  "mixer":   { "entry": "src/mixer.mesh" } },
  "libraries":  { "model":   { "entry": "lib/model.luau" } }
}
```

```lua
local Volume  = require("@mesh/audio")            -- default component
local Mixer   = require("@mesh/audio/mixer")      -- named component
local audio   = require("@mesh/audio/model")      -- library
```

This matches [00 §3](../../../docs/spec/00-philosophy.md) ("may explicitly
declare additional public contributions") and the existing library form
`require("@mesh/drawing/path")`. All of the roughly 55 cross-module component
imports in the tree are the bare form today, so nothing conflicts.

Everything not listed is private:

- A file path import across modules (`require("@x/y/src/internal.mesh")`) is an
  error.
- A component's public API is: exposed `<props>`, declared events and callback
  props, declared tokens, `part` names, slot names. `expose = false` props are
  internal and not settable by a parent (already true; it surprised an author
  on 2026-12-15, so the diagnostic should name the prop and say why).
- A module's top-level `"private": true` gains a graph meaning: it may be
  required only by modules in the same bundle (`private_module_import`
  otherwise), it is omitted from pickers and palettes, and it has no semver
  obligation. Shell chrome is private by default in the scaffold.

### 5.3 Version resolution

- **One version of a module id per installation.** One process, one settings
  namespace per id, one capability approval per id; two versions of
  `@mesh/audio` side by side would need all three to be versioned. Cargo allows
  duplicates across majors; MESH should not.
- Ranges are semver, as shipped. Resolution picks the highest version that
  satisfies every requester among the bundles being installed plus what is
  locked; the lock pins it.
- A conflict is an install-time refusal that names both requesters and offers
  the two real ways out: update the older requester, or fork it.
- Dependencies are declared **bundle to bundle** for fetching and **module to
  module** for the graph. A shell bundle says `"requires": { "@mesh/base":
  "^1.2" }`; its modules still list the modules they import.

### 5.4 Cycles

- Module `uses.modules` edges must be acyclic (component and library imports).
- Extension-point contributions create no edge to the host (shipped,
  [01 §4.3](../../../docs/spec/01-module-system.md)). This is what lets
  `@mesh/audio` contribute a Settings page while Settings imports nothing from
  it, and it must stay.
- Composition `extends` is acyclic (shipped). Theme `extends` likewise.
- Bundle `requires` is acyclic. A shell bundle may not be required by
  `@mesh/base`.

### 5.5 Lockfile

`mesh.lock` v3 stays the single lock. Add a `bundles` map; modules point at it.

```json
{
  "schemaVersion": 4,
  "generation": 12,
  "bundles": {
    "@alice/zenith": {
      "version": "1.2.0",
      "source": { "kind": "git", "url": "https://example.org/alice/zenith", "reference": "v1.2.0" },
      "revision": "abc123…",
      "digest": "sha256:…",
      "trust": "community",
      "requires": { "@mesh/base": "^1.2.0" },
      "requestedBy": ["profile:zenith"]
    }
  },
  "modules": {
    "@alice/zenith-bar": { "bundle": "@alice/zenith", "path": "modules/bar",
                           "version": "1.2.0", "digest": "sha256:…" }
  }
}
```

A module installed alone (today's path) is a bundle of one with an implicit
manifest; nothing shipped breaks.

---

## 6. Downloading and sharing shells

### 6.1 The bundle format

```text
zenith/                         one Git repository or archive
  bundle.json
  bundle.sig                    optional detached signature
  README.md
  preview/desktop.png
  composition/module.json       @alice/zenith            kind: composition
  modules/
    bar/                        @alice/zenith-bar         kind: ui, private
    dashboard/                  @alice/zenith-dashboard   kind: ui, private
    frame/                      @alice/zenith-frame       kind: ui, private
  theme/                        @alice/zenith-theme       kind: theme
```

```json
{
  "schemaVersion": 1,
  "name": "@alice/zenith",
  "version": "1.2.0",
  "description": "A thin frame around the screen with a vertical bar and drawers.",
  "license": "MIT",
  "repository": "https://example.org/alice/zenith",
  "meshApi": ">=0.1",
  "modules": ["composition", "modules/bar", "modules/dashboard", "modules/frame", "theme"],
  "shell": "@alice/zenith",
  "requires": { "@mesh/base": "^1.2.0" },
  "sources":  { "@mesh/base": { "index": "mesh" } },
  "preview":  ["preview/desktop.png"]
}
```

Rules:

- `modules` is an explicit list of relative paths; no scanning. Each member's
  `name` must be in the bundle's scope and start with the bundle's name or be
  the bundle's name. That gives ownership without a registry account system.
- `shell` names the composition that `mesh-shell shell add` instantiates. A
  bundle without it (a widget set, a theme collection, a provider set) is
  installed and made available, nothing more.
- A shell bundle should not contain backends. If it does, install says so
  prominently, because that is the only way a "theme download" could gain host
  access.
- No install scripts, hooks or build steps. Install is copy and validate, as
  [02 §1](../../../docs/spec/02-installation.md) already states for modules.
- `requires` and `sources` are the bundle-level form of the shipped
  `mesh.uses.sources`.

### 6.2 Sources

| Source | Form | Status |
| --- | --- | --- |
| Path | `mesh-shell install ./zenith` | shipped for one module; extend to bundles |
| Git | `mesh-shell install https://…/zenith#v1.2.0`, optional `?dir=` for a bundle inside a larger repository | shipped for one module; extend |
| Index | `mesh-shell install @alice/zenith` resolved through a **static index**: a Git repository of JSON files mapping `name → versions → { git, revision, digest, signature }` | new; no server, no accounts; the Cargo index and HACS model |
| Archive | `.tar.zst` with a digest, fetched by URL from an index entry | later; needed only for release speed |
| Nix | A flake output per bundle and a home-manager module that links bundles into a read-only bundle directory | new; needs the search path below |

Install roots become a search path, lowest to highest:

```text
/usr/share/mesh/bundles      or a Nix store path   read-only, distribution
~/.local/share/mesh/bundles                          managed by mesh-shell (lock + store)
<dotfiles>/modules                                   authoring; unmanaged source
```

The same module id in two roots is a `duplicate_module` error, except where the
higher one is a tracked fork or is named in an explicit root-graph override
(the Cargo `[patch]` idea). Silent shadowing by directory order is how a stale
copy ends up running.

### 6.3 Trust and review on install

The shipped pieces are capability levels with confirmation, `module.sig`,
`trustPolicy.keys` and `trustPolicy.minimum`, and lock provenance with a trust
tier. The bundle adds one review instead of twelve:

```text
$ mesh-shell install @alice/zenith
@alice/zenith 1.2.0   git https://example.org/alice/zenith @ abc123   unsigned (community)
  5 modules: 1 composition, 3 ui (private), 1 theme. No backends.
  Requires @mesh/base ^1.2.0 (installed 1.3.1).

  Capabilities requested (union)                    by
    normal    shell.surface, theme.read, locale.read   bar, dashboard, frame
    normal    service.wm.read, service.audio.read      bar
    elevated  service.session.control                  dashboard      [confirm]
  Nothing is activated until you run: mesh-shell shell add @alice/zenith
```

- One signature per bundle (`bundle.sig` over name, version and tree digest),
  verified against the scope's key in `trustPolicy.keys`. Keys are bound to
  scopes, so a valid key for `@alice` cannot sign `@mesh/audio`.
- Compositions and themes hold no capabilities (shipped for compositions), so
  a bundle of only those needs no confirmation at all. That is the common
  "download a look" case and it should be frictionless.
- Approvals are stored per module, as today, but written by the bundle
  transaction. That closes the 2026-12-15 failure where a manifest gained a
  capability and the approval list did not.
- `mesh-shell shell try <bundle>` runs the candidate in the headless harness
  (`tools/headless-shell`) and prints a screenshot path, so a shell can be
  looked at before it touches the live session.

### 6.4 Updates and user changes

Shipped and sufficient: update as a transaction with a refusal point,
`--keep`/`--replace` on local edits, capability re-approval, rollback by lock
generation, profiles as `from` plus deltas, retained orphaned overrides, forced
uninstall that flattens affected profiles, tracked forks with rebase.

What bundles add:

- Update, rollback and uninstall act on the bundle. A shell is never left with
  its bar at 1.3 and its dashboard at 1.2.
- Uninstalling a shell bundle removes its private modules with it; shared
  modules stay while another bundle requires them (`requestedBy`).
- User customization lives in exactly three places, none inside an installed
  bundle: the profile's deltas, the user stylesheet and token overrides, and
  tracked forks. An update therefore never has to merge user edits unless the
  user forked.
- A public module that renames a prop, part or slot in a major version may
  declare the old name as an alias for one major, so stored profile overrides
  survive (open question 12).

### 6.5 Profile import and export

A profile is a user's instance; a composition is a publishable shell. Two
operations connect them:

- `mesh-shell profile export <id> --out my.profile.json` writes the profile
  document plus a `requires` block (bundles, versions, sources) taken from the
  lock. It omits machine-local values. The live `config/profiles/glass.json`
  shows why: it stores an absolute backdrop path under the owner's home
  directory, a locale and keyboard assignments. Settings keys need a
  `portable` classification in their declarations so export can drop or flag
  them.
- `mesh-shell profile import my.profile.json` installs the required bundles
  through the normal review and creates the profile inactive.
- `mesh-shell profile publish <id> --as @me/desk` turns the profile's deltas
  into a new composition that `extends` its `from`, inside a scaffolded bundle.
  This is "save my setup as a shell", and it produces something versioned,
  signable and forkable instead of a loose JSON file.

---

## 7. Migration plan

Each step ships alone and leaves the tree working. Sizes: S is under a day, M
is a few days, L is a week or more. Module edits must happen in a worktree; the
live shell hot-reloads the main checkout.

| # | Step | Size | Core change | Deletes |
| --- | --- | --- | --- | --- |
| 1 | **Grain report.** `mesh-shell doctor --grain`: modules with one consumer, UI modules by number of rooting compositions, capability counts, domain interfaces read without the domain model. Turns §1 into a regression check. | S | doctor only | — |
| 2 | **Drop redundant provider bindings.** Remove bindings that name the sole implementer from the 26 compositions; keep `mesh.audio`. Verify first that inference activates the same set. | S | none | about 400 lines of composition JSON |
| 3 | **Host preset.** `@mesh/host-hyprland` composition holding providers and background services; the root graph (or a profile `host` field) names it; layering becomes host → shell → profile. Shells stop naming compositor backends. | M | profile resolution gains one base layer | `providers` and `backgroundServices` from every shell composition |
| 4 | **Models.** Add `model` libraries for clock, audio, power, workspaces, media and network, extracted from the best existing implementation of each. Port shells one domain at a time; each port is its own commit with a headless gallery diff. | S per model, M per domain port | none (named library exports already work) | duplicated tick, format, threshold and label code in 20–45 modules per domain; `@mesh/volume-presentation` |
| 5 | **Domain UI modules.** Merge the nine `*-widget` modules and their popovers into `@mesh/<domain>` modules with named exports; merge `profile-menu` into `profile-switcher`. | M | `provides.components` named exports | about 12 modules and their manifests, catalogs and approvals |
| 6 | **Region contracts and slot context.** Rename `mesh.navigation.item` to `mesh.panel.item`, add the contracts in §4.4 and the `context` section. Add a generic `@mesh/panel`. | M | extension-point `context` | `navigation-bar` as a special case |
| 7 | **Port bars by class** (§4.8): thin bars to `@mesh/panel` plus `nodeSlots`; chrome bars to slots; split `glass-bar`'s panels into contributions. | L, per shell | none | `orbit-bar`, `meridian-ribbon`, `halo-orb` and similar; private clocks, status rows and workspace strips |
| 8 | **Theme `extends` and contract 1.2 material group.** Rebase every theme on a base theme; move the material tiers into the contract. | M | theme composition, token contract | roughly 400 lines from each of about 25 themes; every `@module "@mesh/glass-material"` block that only restates defaults |
| 9 | **Bundles on disk.** Regroup `modules/` into `bundles/<name>/…` with `bundle.json`; discovery reads bundle manifests; `private` enforced; versions inherit. Rename shells (drop `-desktop`). | M | discovery, `private_module_import` | the flat `modules/<kind>/` layout; per-module version noise |
| 10 | **Bundle install.** Path and Git install of a bundle, lock v4, union capability review, `bundle.sig`, bundle-level update, rollback and uninstall. | L | package engine | one-module-per-repository as the only route |
| 11 | **`themeBinding` and profile cleanup.** Compositions declare `paired`; hand-written theme pins leave the 25 profiles. | S | profile creation | pins in `config/profiles/*.json` |
| 12 | **Sharing.** Profile export, import and publish; static index; `shell try`. | M | CLI, index reader | — |
| 13 | **Read-only roots and Nix.** Search path, duplicate detection, flake output. | M | discovery | — |
| 14 | **Split the gallery.** Keep `base`, the host presets, devtools and two or three reference shells in this repository; move the rest to a shells repository installed through step 10. | S | none | about 20 shell bundles from the core repository |

Steps 1, 2, 4 and 8 need no new concept and pay back immediately; do them
first. Steps 9 and 10 are the structural change. Step 14 depends on the owner's
answer to open question 10.

Per [the no-compatibility rule](../../../AGENTS.md), renamed ids and removed
manifest fields are rejected with a migration diagnostic, not aliased.

### What not to do

- **No new module kinds** for widget, shell or bundle. Roles are conventions;
  kinds are for different manifests and lifecycles.
- **No mixed-kind module** that is at once interface, backend and UI. It would
  merge the swap point (provider) with the thing that must stay stable
  (contract), and widen every grant.
- **No single `@mesh/widgets` module.** Capability union defeats review.
- **No theme access to internals**: no template overrides, no class selectors
  as API, no script in themes. GNOME's extension and theme breakage is the
  cautionary case.
- **No shell-owned backends** and no provider bindings in shells beyond a
  genuine requirement. [01 §5.2](../../../docs/spec/01-module-system.md) already
  says a composition binds and never owns; the bindings should move too.
- **No forcing art-directed shells into the generic panel.** They keep their
  markup; they give up only their duplicated logic.
- **No two versions of one module id at once.**
- **No registry service with accounts, uploads or server-side code.** A static
  index over Git is enough and cannot go down.
- **No install or update hooks.**
- **No CSS in compositions.** Layout decisions are placement, slots and props;
  look is the theme's.
- **No bulk mechanical merge of the 50 monoliths.** Port by domain with a
  visual diff each time; the 2026-12-13 redesign day shows what unreviewed bulk
  authoring costs afterwards.

---

## 8. Open questions for the owner

1. **Name of the distribution unit.** *Bundle*, *kit*, *collection*, or lift the
   ban on *package*? **Recommend bundle**: no collision with `mesh.packages`
   vocabulary in the spec, none with "resource pack".
2. **Separate `bundle.json`, or make the composition module the bundle root?**
   **Recommend a separate file.** Widget sets, provider sets and theme
   collections are bundles with no composition, and a bundle is a source, not a
   graph node.
3. **Where does host wiring live?** In the machine-level root graph, in a host
   preset composition the root graph names, or in a `host` field per profile?
   **Recommend a host preset composition named by the root graph**, with a
   profile allowed to override single bindings. One machine has one
   compositor; profiles should not each restate it.
4. **Does the theme follow the user or the shell?** 25 of 28 profiles pin
   today. **Recommend `themeBinding: "recommended" | "paired"`** on the
   composition (§4.6), which amends one sentence of 01 §5.2 while keeping the
   user's explicit choice on top.
5. **Where do models live?** In the domain UI module as a library export, in
   the interface module as a "client library", or in separate library modules?
   **Recommend the domain UI module.** Interface modules stay data-only as the
   spec says; separate library modules recreate the micro-module problem.
   Sub-question: JavaScript and TypeScript components cannot import Luau
   libraries; decide whether models are Luau-only or need a neutral form.
6. **Named component exports** (`provides.components`,
   `require("@scope/name/export")`). **Recommend yes**; it is what makes domain
   modules possible without multiplying modules.
7. **Slot context** as a host-to-contribution channel in extension-point
   contracts. **Recommend yes**, limited to a small enumerated set
   (orientation, density, edge); it replaces per-widget `rail`/`compact` props.
8. **Themes styling declared parts.** Confirm whether `@module` blocks accept
   `::part()` today (04 §4.2 implies it; only the user stylesheet documents
   it). **Recommend allowing it** and making class and id selectors in
   published themes an error.
9. **Theme inheritance and the material group in contract 1.2.**
   **Recommend both.** Alternative for the material group: keep it a family
   and make the base theme define it; weaker, since a theme not extending the
   base can still omit it.
10. **How many shells live in the core repository?** **Recommend three**
    (Desk as the standard reference, Glass as the rich one, one art-directed
    shell as the rung-4 reference), each kept as a test of the ladder, with the
    other 25 in a gallery repository. The alternative is keeping all 28
    in-tree, which keeps the core repository's module tests and UX sweeps
    proportional to 28 shells.
11. **Scope policy.** Keep everything in `@mesh`, or reserve `@mesh` for base,
    hosts and devtools and move gallery shells to another scope?
    **Recommend reserving `@mesh`** and doing the rename once, with step 9.
12. **Rename aliases for public props, parts and slots** across one major
    version. **Recommend yes for props and slots** (they are stored in user
    profiles), **no for parts** (a stylesheet rule that stops matching is
    already reported by doctor and stays stored).
13. **Index.** None, a static Git index, or a hosted service?
    **Recommend a static Git index, after bundle install works**; Git URLs are
    enough until there are third-party authors.
14. **Enforcement of the grain rule.** Advisory doctor report, or a failing
    check for `@mesh/base`? **Recommend advisory for third parties, a failing
    check for bundles in this repository** once step 7 is done.

---

## 9. Method and limits

- Counts were produced on 2026-12-16 by scripts over `modules/**/module.json`,
  `config/profiles/*.json` and `config/module.json`; line counts include every
  text file in a module directory. "Rooted by N compositions" reads
  `compose.roots` only, so a module reached solely through `extends`, slots or
  imports counts as zero.
- The domain-duplication numbers are greps and manifest interface declarations.
  They show how many modules touch a domain, not how many lines are duplicate.
- Not verified against the Rust loader: discovery depth under `modulesDir`,
  whether sole-provider inference activates exactly what the explicit bindings
  do, whether `uses.modules` is enforced for every `require`, whether
  `"private": true` has any effect today, whether `ui` modules may declare
  `provides.libraries`, and whether theme `@module` blocks accept `::part()`.
  Steps 2, 4, 5 and 8 each begin by checking the relevant one.
- Nothing was built or run. Comparisons with other systems are from general
  knowledge, not from a fresh reading of their current documentation.

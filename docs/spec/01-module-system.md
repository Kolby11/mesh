# 01 — Module System

> Part of the [MESH Specification](README.md). Principles and canonical
> vocabulary: [00 — Platform Philosophy](00-philosophy.md).

A **module** is the installable MESH unit. An **interface** is the contract.
A **provider** implements the contract. A **frontend** consumes the contract.
Shared Luau **libraries** hold reusable implementation patterns. **Resource
packs** (icons, fonts, themes, languages) map semantic names to assets.

This one workflow covers UI, backends, themes, icon packs, and libraries: users
create modules, modules compose through interfaces and resources, and the Rust
core remains a generic runtime.

## 1. Vocabulary

Use these terms precisely in code, docs, diagnostics, and planning. Old terms
(*package*, *plugin*, *trait*, *addon*, `package.json`, `mesh.toml`) are
replacement debt, never public synonyms.

| Term | Definition |
| ---- | ---------- |
| module | Installable, configurable MESH unit (`module.json` at its root). |
| module kind | The module's primary role: `ui`, `backend`, `interface`, `composition`, `library`, `theme`, `icon-pack`, `font-pack`, `sound-pack`, `language-pack`. |
| element | Base UI primitive exposed by MESH core (`box`, `button`, `icon`, …). |
| component | User-authored reusable `.mesh` unit composed from elements/components. |
| interface | Named, versioned contract: state fields, methods, events, types, consumer capabilities. Data, not code. |
| extension point | Named, versioned UI contract: a region one module hosts and other modules fill (§4.3). |
| composition | Installable module selecting roots, providers, resources, and slot arrangement (§5.2). |
| provider | Implementation of a service interface by a backend module or an explicit built-in core service (§5.4). |
| contribution | Something a module adds to the installed graph (`mesh.provides.*` or `mesh.contributes.*`). |
| dependency | Something a module needs (`mesh.uses.*`). |
| capability | Permission for a host API or service operation (`shell.surface`, `service.audio.read`, …). |
| resource pack | Module kind contributing semantic-name → asset mappings. |
| library | Module contributing importable Luau code. |
| entrypoint | Named launch/UI entry contributed by a module. |

## 2. Design authority

[00](00-philosophy.md) defines the ownership rules: core owns platform
invariants and built-in mechanisms; modules own desktop experiences and domain
services. Backends expose stable domain state, frontends derive presentation,
and access follows explicit contracts and grants. Core-provided services in
§5.4 are platform authorities, not exceptions for privileged module names.

There is one manifest and component model. Reduce ceremony within that model
(inline contracts, sole-provider selection), while keeping dependencies,
exports, and permissions explainable from declarations. The schemas below
implement these principles; they do not define a second philosophy.

## 3. The manifest — `module.json`

**Status: shipped** (canonical loader with migration diagnostics; superseded
sections still present in code are deletion targets — see §3.4).

Every module has one `module.json` at its root. Top-level fields are package
identity and release metadata (`name`, `version`, `description`, `license`,
`repository`, `private`). All MESH behavior lives under `mesh`.

```json
{
  "name": "@alice/volume-panel",
  "version": "0.1.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "ui",
    "entry": "src/main.mesh",
    "uses": {
      "modules": { "@alice/volume-popover": ">=0.1.0" },
      "interfaces": { "mesh.audio": ">=1.0" },
      "resources": { "icons": ["@mesh/icons-default"] },
      "capabilities": ["shell.surface", "service.audio.read", "service.audio.control"],
      "iconRequirements": { "required": ["audio-volume-muted", "audio-volume-high"] }
    },
    "provides": {
      "layout": [{ "id": "main", "entrypoint": "src/main.mesh", "label": "Volume Panel" }]
    },
    "contributes": {
      "i18n": [{ "id": "en", "locale": "en", "path": "config/i18n/en.json" }],
      "keybinds": {
        "mute": {
          "label": { "t": "keybind.mute.label", "fallback": "Mute audio" },
          "trigger": { "kind": "shortcut", "key": "m" }
        }
      }
    },
    "surface": { "anchor": "top", "layer": "top" },
    "accessibility": { "role": "toolbar" },
    "i18n": { "defaultLocale": "en", "supportedLocales": ["en"] }
  }
}
```

Rules:

- Module identity is npm-style top-level `name` (`@scope/name`); never a
  top-level `id` or `type`.
- `mesh.entry` fills `entrypoints.main`; for simple frontends it also creates a
  default `main` layout contribution when `mesh.provides.layout` is absent.
- `mesh.uses` holds everything the module *needs*: module deps, interface
  deps (`interfaces` / `optionalInterfaces`), resource-pack deps
  (`resources.icons/fonts/sounds/themes/i18n`), host capabilities, runtime binaries,
  icon requirements.
- `mesh.provides` holds general graph contributions such as layout entries,
  extension points, libraries, and fonts. The shared typed envelope
  for theme packs, icon packs, i18n catalogs, keybind actions, and externally
  callable actions ([11 §4.4](11-automation-ipc.md#44-module-actions)) is
  `mesh.contributes`; each bucket keeps its domain-specific payload.
- **Shipped — named component exports.** `mesh.provides.components` maps an
  export name to the `.mesh` file that roots it, beside the default `entry`:
  `"components": { "mixer": { "entry": "src/mixer.mesh" } }`. A module that
  lists the exporter in `mesh.uses.modules` imports it with
  `local Mixer = require("@scope/name/mixer")` and writes `<Mixer />`
  ([03 §1](03-components.md#1-the-mesh-file)). Names start with a lowercase
  letter and contain lowercase letters, digits, `-` and `_`; the entry is a
  `.mesh` file inside the module. An exported component runs as its module:
  the module's id, grants, catalogs, settings namespace and module-scoped
  styles. A file that is not exported cannot be imported from another module.
  Graph diagnostics: `component_export_missing_entry` (the file does not
  exist) and `component_export_shadows_library` (a library file of the same
  name under the module's own namespace could no longer be loaded).
- `mesh.implements` is only for backend provider records.
- The validator keeps buckets strict: module/resource deps are `@scope/name`
  ids; interface deps are dotted contract names (`mesh.audio`); capabilities
  are permission names (`service.audio.read`, `shell.surface`).
- Old manifest inputs (`package.json`, `mesh.toml`, `plugin.json`, legacy
  top-level `id/type/api_version`) **fail loading** with a replacement
  diagnostic. Multiple manifest files in one module fail until resolved.

### 3.1 Closed core, open provides

**Status: target.**

Core `mesh` fields (`kind`, `entry`, `uses`, `implements`, `surface`,
`accessibility`, `i18n`, `theme`, pack sections, and the typed
`contributes` buckets) are a **closed schema**: unknown core fields and
near-miss typos produce diagnostics. `mesh.provides.*` and
`mesh.uses.resources.*` are **open namespaces**: unknown
contribution kinds are preserved in the installed graph as typed opaque records
so third-party tools/modules can define new contribution kinds without a core
release. Superseded manifest sections in code (`ServiceSection`,
`DependenciesSection`, `AssetsSection`, `ExportsSection`, `IconsSection`, dead
generations in `model.rs`) are deleted outright.

### 3.2 Module kinds

| Kind | Purpose | Kind-scoped sections |
| ---- | ------- | -------------------- |
| `ui` | `.mesh` component: a shell surface, a widget or an embeddable component | optional `mesh.surface` (default placement), `mesh.accessibility`, `mesh.contributes.keybinds`, `mesh.contributes.actions`, `mesh.theme`, `mesh.fonts` |
| `backend` | Provider implementing interfaces (Luau `main.luau`) | `mesh.implements`, `mesh.uses.binaries`, in-script `props {}` |
| `interface` | Data-only contract package | `mesh.interface` |
| `composition` | An installable shell composition: roots, provider bindings, resources, extension point arrangement | `mesh.compose`, `mesh.extends` |
| `library` | Importable Luau helpers or a theme token family; grants no capabilities | `mesh.provides.libraries`, `mesh.theme.tokens` — see [04 §4.1](04-styling.md#41-token-families) |
| `theme` | Theme tokens + component defaults (CSS) | `mesh.contributes.themes` — see [04](04-styling.md) |
| `icon-pack` | Semantic icon name → asset mappings | `mesh.contributes.icons` — see [05](05-icons.md) |
| `font-pack` | Font role → installed family mappings | `mesh.font_pack` — see [06](06-fonts.md) |
| `sound-pack` | Sound cue → audio file mappings | `mesh.sound_pack` — see [13](13-sounds.md) |
| `language-pack` | Translation catalogs for other modules | `mesh.contributes.i18n` — see [07](07-i18n.md) |

**Shipped:** a `ui` module has one primary public component; extra public
entries are explicit contributions (§4.3). Other modules consume it with
`require("@scope/name")`. `mesh.surface` is optional default placement: a `ui`
module that declares it is mounted as a root on direct install and in the legacy
root graph, and contributes its default layout entry. Without it, install only
makes the component available. Profiles may explicitly mount any `ui` module as
a root instance (`mesh-shell profile add <profile> <module>`). A root without
declared placement takes core defaults plus the instance's sparse `surface`
override and runs with its existing capability grants. Required interfaces gate
activation either way.

The former `frontend` and `component` kinds are rejected with a migration
diagnostic: replace either with `"kind": "ui"`. A frontend's `mesh.surface`
stays as its default placement.

Theme, icon-pack, font-pack, sound-pack and language-pack remain separate kinds. A mixed
resource-pack kind was evaluated and not adopted: each resource has its own
selection rule (one theme, ordered icon and font pack chains, language packs
scoped to a target module), so a mixed pack would still need per-resource
profile selection and validation. Distributing a matching set is a packaging
concern: separate modules can be installed together and selected by a
composition (§5.2).

### 3.3 Surface placement (`mesh.surface`)

**Status: shipped.**

`mesh.surface` carries **placement only** — the compositor concerns CSS cannot
express. Declare only deltas; omitted fields fall back to core defaults.

`role` picks which compositor protocol realizes the surface, and thereby which
of the other fields apply:

| `role` | Protocol | Placement fields |
| ------ | -------- | ---------------- |
| `layer` (default) | `zwlr_layer_shell_v1` — shell chrome: panels, launchers, overlays | `anchor`, `center`, `layer`, `keyboard_mode`, `output` |
| `window` | `xdg_toplevel` — an ordinary application window that tiles, floats, moves between workspaces, and closes | `title`, `appId`, `resizable`, `decorations` |
| `lock` | `ext_session_lock_surface_v1` — the lock screen, covering one whole output while the session is locked | none |
| `auth-prompt` | `zwlr_layer_shell_v1` — the dialog a program's request for administrator access appears in, on the `overlay` layer with the exclusive keyboard | none |

`visible_on_start` and `blur` apply to `layer` and `window`. A `lock` surface
ignores `visible_on_start`: it starts hidden, and only the session-lock
authority (§5.4) maps and unmaps it. Show, hide and role requests from scripts,
keybinds or the IPC are refused for it, `promotable` is a graph diagnostic on
it, and no setting moves a surface into or out of the role. The same holds for
an `auth-prompt` surface, which only the authentication agent
([§5.4](#authentication-agent)) shows and hides; its size is CSS, its placement
is fixed. A `left` or `right` layer surface
sits in the top corner of its edge; `center: true` centers it vertically on
that edge instead.

Runtime revision 5 also supports `top-left`, `top-right`, `bottom-left` and
`bottom-right` layer anchors. A corner is anchored to its two named edges at
the measured surface size. It honors both corresponding margins and does
not reserve an exclusive strip or span either dimension. `center` has no
effect at a corner. An author using a corner declares `mesh.minRuntime` of
at least 5.

**Shipped — surface aliases.** `aliases` (both roles) lists well-known names
such as `launcher`, `control-center`, `settings` or `bar`. The surface
commands (`shell:show_surface:`, `hide_surface`, `toggle_surface`,
`focus_surface`, and `mesh-shell surface show|hide|toggle|focus`) accept an
alias where no surface instance or module id matches, and address every
active root surface that declares it; toggling shows them all unless one is
visible. A compositor keybind bound to an alias therefore reaches whichever
surface the active profile provides ([10 §5](10-keyboard.md#5-global-hotkeys)).
Like `promotable`, aliases are author-only and never a user setting. The
shipped vocabulary is `launcher`, `control-center`, `notifications`,
`session`, `recorder`, `settings`, `keybinds`, `cheatsheet`, `wallpapers`, `bar`,
`inspector` and `layout-editor`.

A root script may implement `onSurfaceAlias(event)` to present several
panels in one persistent surface. For a matching alias the callback receives
`alias`, `action` (`show`, `hide` or `toggle`), the instance `id` and its
current `visible` flag. Each output instance receives its own callback.
The handler owns the command for that surface. A root without this callback
retains ordinary visibility handling. Concrete module and instance IDs,
focus requests, lock and `auth-prompt` surfaces bypass the callback. Returned shell effects
run with the receiving component's permissions.

**Shipped — exclusive groups.** `exclusive_group` (both roles) names a set of
mutually exclusive overlays. When a show or toggle request makes a root
surface visible, the shell first hides every other visible root surface whose
manifest declares the same group; surfaces in other groups or in none are
untouched, and hiding never shows anything. The shipped `overlay` group holds
Settings, the Glass dashboard, the wallpaper picker, the app grid and the radial launcher, so
their translucent panels never stack. The group is the module's own statement
about its surface: it is author-only, never a user setting, and grants no
privilege — any surface may join a group, and joining only lets other members
hide it. Popovers are not root surfaces and do not take part.

```json
"surface": {
  "role": "window",
  "title": { "t": "settings.title", "fallback": "Settings" },
  "appId": "mesh.settings",
  "visible_on_start": false
}
```

Fields belonging to the *other* role are a **graph diagnostic**
(`surface_role_field_mismatch`), not a silently ignored key: a block that names
both an anchor and `role: "window"` states two incompatible intents, and a
compositor places a toplevel regardless of what the manifest asks.
Surface enum values are checked with the same canonical parsers used by runtime
resolution before role policy is applied; an unknown value produces an
`invalid_surface_enum` graph diagnostic naming the path, value, and canonical
allowed values rather than silently selecting a default.

#### Outputs

**Status: shipped.**

`output` (layer role) says which outputs a root is shown on: `follow` (the
default) uses the profile's `shell.outputs.mode`, `every` shows it on every
output, `primary` on the primary output, and a connector name (`"DP-1"`) pins
it to that output. A connector is a machine-specific choice and belongs in a
profile's placement (`roots.<id>.surface.output`), not a module manifest. The
modes, the primary output and the tie rule for outputs sharing an edge are in
[08 §1.3](08-settings.md#13-outputs).

The class of a root decides where `split` puts it, from its static placement
only, so a CSS size change never moves a surface between outputs:

| Root | `split` places it on |
| ---- | -------------------- |
| `layer: "background"` (a wallpaper) | every output, in every mode |
| a layer surface visible on start | the output owning its anchor edge of the combined desktop |
| a layer surface hidden on start | one instance on the active output (§ below), the primary when none is known |
| `role: "window"` | wherever the compositor puts it |
| `role: "auth-prompt"` | the active output |
| `role: "lock"` | the primary output while unlocked; every connected output while the session lock is held, ignoring mode and per-root overrides (core fallbacks cover every output if any lock UI instance is unhealthy) |

The active output is the output of the surface the pointer or keyboard focus
last entered. An on-demand root follows it while hidden and keeps its output
while shown, in every mode; `output: "every"`, `"primary"` or a connector name
override that. A root meant to appear on every monitor at once, such as a
transient identification overlay, declares `output: "every"` and is shown and
hidden like any root: its instances mirror the root's visibility.

When a layer changes outputs, the shell releases the previous compositor
surface before mounting another instance on that output. A pending frame
callback on the old monitor cannot keep a second copy of the bar there.

A script reads the connector its instance is placed on as `surface.output`, its
instance id as `surface.id`, the logical edge insets reserved by visible
exclusive-zone layer surfaces on that output as
`surface.safe_area` (`{ top, right, bottom, left }`), and the remaining usable
output extent as `surface.work_area` (`{ width, height }`, absent until an
output is resolved): a read-only global the host republishes when placement,
output geometry, or exclusive zones on that output change (`surface.output` is
absent until one is resolved). Effects run again when it is republished to a
component that has read the global; one that never has is not rendered for it.
Starting with runtime revision 5, templates and scripts can also read
`surface.edge` and `surface.orientation`. They follow the same resolved
placement as the [styling context](04-styling.md#context-rules-context).
A horizontal bar reads `top` or `bottom`, a vertical rail reads `left` or
`right`. Corners publish `top` or `bottom` and `horizontal` so their content
can open toward the screen centre. Windows and lock surfaces report `none` and `horizontal`. Moving a
layer or promoting it to a window updates nested components too.

Since runtime revision 6, `surface.visible` stays true while a root is leaving. It becomes false once
the compositor acknowledges unmapping, or at unmap on a synchronous backend.
This lets an effect transfer focus after an exclusive layer has released the
keyboard. The opaque `surface.presentation_id` changes on show, including an
interrupted exit, or when a lock or credential dialog interrupts the unmap.
An action deferred until hide must discard its target on a changed id. A
late acknowledgement from a previous showing cannot hide a reopened root.

Each entry in `mesh.settings` `outputs.connected`
carries the same per-output `safe_area` and `work_area`; during a profile
switch it keeps the previous insets until the outgoing surfaces have retired. `@mesh/monitor-identify`
is the shipped example: Settings › Display › Identify shows it for three seconds
and each instance labels its own output.

A root's own instance takes its first output and keeps its instance id, VM and
storage. Each further output gets a separate component instance with its own
state, addressed as `<instance id>@<connector>` (`@mesh/glass-wallpaper#default@DP-2`).
Such an instance reads the root's settings and props, is not a profile root,
and shows, hides and toggles with its root; module ids and aliases resolve to
the root alone. When outputs are connected, disconnected or rearranged, or the
placement inputs change, placement is resolved again: a surface whose output
changed has its compositor surface recreated on the new output (only the
Wayland object is swapped, as for a role change), and per-output instances are
mounted or retired.

For a surface whose manifest declares `promotable`, the user can move it
between roles through the sparse settings store (`"surface": { "role":
"window" }`, [08](08-settings.md)) — the author's `role` is the startup
default. A non-promotable surface rejects a stored role change, and the
author-only capability is never a user setting.

#### Promotable surfaces

**Status: shipped.**

`"promotable": true` says the surface may be moved between roles *while it is
running* — popped out of the shell into a window, and docked back. `role` then
names the role it **starts** as.

```json
"surface": {
  "role": "layer", "promotable": true,
  "anchor": "top", "layer": "overlay", "keyboard_mode": "on_demand",
  "title": { "t": "settings.title", "fallback": "Settings" },
  "appId": "mesh.settings"
}
```

A promotable surface is the **one exemption** from the role-mismatch diagnostic
above: it is realized under both protocols at different points in its life, so
both field sets apply to it and declaring both is the only way to describe it.
Each set takes effect in the role it belongs to.

Promotion is opt-in because it is a claim about the component, not about the
manifest: a root laid out as a 32px panel widget is not automatically a sensible
window. A runtime role change is **refused** for a surface that does not declare
it.

The change is non-destructive. Only the compositor object is swapped — the
component's Lua VM, retained tree, page selection, scroll offsets, focus, and
service subscriptions all survive, because none of them is role-dependent. Three
paths trigger it:

| Trigger | Reaches |
| ------- | ------- |
| `mesh.shell.set_surface_role(surface_id, role)` | in-surface controls (a "pop out" button) |
| `mesh.shell.toggle_surface_role(surface_id)` | a control that flips whichever role is current |
| `shell:promote_surface:<id>`, `shell:demote_surface:<id>`, `shell:toggle_surface_role:<id>` over the automation IPC | a *compositor* keybind, since MESH keybinds are focused-surface actions and cannot grab a global hotkey ([11](11-automation-ipc.md)) |

These role requests accept an exact surface instance ID or a module ID when
that module has exactly one root surface, just like show/hide/toggle. With
multiple root instances, callers must supply the instance ID.

A component tells the two apart in CSS with `:windowed`
([04 §6.1](04-styling.md)) rather than in script state, so its chrome follows
the surface's actual role even when the role was changed from outside it. That
is how one header offers "pop out" as a layer surface and "dock back" as a
window.

Because the roles size in opposite directions (below), a promotable surface goes
through a fresh first-configure pass on every change rather than carrying over a
size measured under the other role.

#### Promoted embedded widgets

**Status: shipped.** An embedded widget can be promoted without promoting its
parent surface. The shell keeps the widget's retained node and shared surface
VM in place, removes its pixels from the parent layout, and paints the keyed
subtree into an independent `xdg_toplevel`. Its state, live `bind:this`
references, handlers, and service subscriptions therefore continue across the
move. A widget can be controlled from Luau with
`mesh.shell.promote_widget(surface_id, node_key)` /
`mesh.shell.demote_widget(surface_id, node_key)`, which take the owning surface
and the retained node key; `mesh.shell.set_widget_role(surface_id, node_key,
role)` is the explicit role form. Closing the promoted window demotes the widget back into its parent.

Surface **sizing is CSS**: the laid-out box of the component root
(`width: 100%` spans the anchored edge, `fit-content` shrinks to content,
`min-*`/`max-*` clamp), measured by `measure_content_size()`. A top or bottom
root whose width is `auto` or `100%` requests the protocol's spanning width;
a fit or fixed width is requested as measured, and the compositor centres it
along that edge. Before the compositor has configured a spanning root's width,
it is laid out at the surface's last width, else its output's width, less its
horizontal margins, so the height it requests holds its text wrapped at that
width. A `fit-content` root nobody has measured yet is laid out in the output's
size less its margins, so its first request is its natural size. A docked left or right root (positive exclusive zone) whose
height is `auto` or `100%` spans the output height and lays out into the
configured height; a fit or fixed height is requested as measured. Top-anchored desktop surfaces on the `bottom` layer with a
measured height reserve buffer space down to the lowest visible effect across
all widgets, including transformed shadows. Core recomputes this space when
widgets change, even if the layout height stays fixed. The reserve leaves
layout, the exclusive zone and the input region unchanged. Every top-level
surface likewise gets transparent room for its root's own `box-shadow`,
outline and `filter` blur (up to 256 logical pixels a side): none on an axis
it spans, equal room on both sides of an axis it is centred on, and on a side
pinned to an output edge only as much as that side's margin, which gives the
room up so the content does not move (a positive exclusive zone grows by the
same amount). A floating window gets room on every side and sets its
`xdg_surface` window geometry to the content; a maximized, fullscreen or tiled
window gets none. The content keeps its place and its input region in either
role. The show/hide
transition is a CSS `transition` on the root; showing a surface that is still
leaving reverses it ([04 §10](04-styling.md)). There are no manifest sizing
fields and no compatibility aliases. See [03 — Components](03-components.md).

The two roles size in **opposite directions**, which is the one thing a
component author must know before setting `role: "window"`:

- A **layer surface** tells the compositor its CSS-measured size. When the
  compositor configures less on a fixed axis (an output smaller than the
  request), that configure binds: the tooltip overlay reserve gives way first,
  then the content lays out into what is left, and pointer input follows the
  same geometry. A root with a definite `width`/`height` keeps requesting that
  size, so pairing it with `max-width: 100%` / `max-height: 100%` lets it fit
  a small output and grow back on a larger one. On an axis the root spans
  (`width`/`height: 100%`), the content takes the whole configured size; the
  tooltip overlay reserve applies only to fixed axes. The reserve exists only
  on compositors without `xdg_popup`; elsewhere a tooltip that leaves the
  content box is promoted to a popup and the layer is exactly its content.
- A **window** is *told* its size by the compositor's configure — tiling
  layout, maximize, fullscreen, interactive resize — and content lays out into
  it. The measured size is only the initial request. A component with a rigid
  root (fixed `width`/`height`, or `min-*` equal to `max-*`) should declare
  `"resizable": false`, which pins the window to that size by reporting it as
  both the toplevel min and max; otherwise write a root that can absorb a size
  it did not choose.

  A root that absorbs it is written in CSS, not in the manifest: the
  compositor's toplevel states arrive as the `:fullscreen`, `:maximized`,
  `:activated`, and `:tiled` pseudo-states on every node of the surface
  ([04 §6.1](04-styling.md)), so a floating size on the base rule and
  `width: 100%` on the filling states is the whole mechanism. Note that
  `"resizable": false` and a fullscreen-aware root are contradictory intents —
  pinning min to max is what stops a compositor from resizing the window at
  all.

  Size and toplevel-state changes apply throughout the surface even when focus
  or hover changes in the same frame. A role switch paints the replacement
  surface in its resting styles, without interpolating its geometry from the
  previous role.

A window has no say in its position: xdg-shell gives the client none. Placement
control comes from compositor window rules keyed on `appId`, which defaults to
the module id.

Closing a window (title-bar button or compositor binding) **hides** the
surface; the module, its services, and its Lua state survive, so reopening it is
the same cheap show as reopening a hidden panel.

### 3.4 What the manifest no longer carries

Per the props model ([03](03-components.md)) and settings model
([08](08-settings.md)):

- **No `mesh.provides.settings` schema.** Settings schemas derive from
  `<props>` (components), in-script `props {}` (backends), and interface
  props (interfaces). A module's settings namespace is its module id; an
  interface's is its contract name. *(The legacy schema is removed; backend
  and interface props remain target work.)*
- **No surface sizing / `display_transition` / `size_policy`.** *(Shipped —
  removed.)*
- **No inline icon mappings in frontends.** Mappings live in icon-pack
  modules; frontends keep only `iconRequirements` and pack deps. *(Shipped
  direction; redundant sections are deletion targets.)*

### 3.5 Runtime compatibility (`mesh.minRuntime`)

**Status: shipped.**

A module that depends on something a MESH binary added (a manifest field, an
element, `.mesh` syntax, a host API, a core interface member) declares the
lowest **runtime revision** that has it:

```json
{ "mesh": { "apiVersion": "0.1", "minRuntime": 2, "kind": "ui" } }
```

The runtime revision is one integer compiled into the binary
(`mesh_core_module::package::RUNTIME_REVISION`, printed by `mesh-shell
version`). The commit that adds something modules can depend on raises it by
one. It is not the package version: that stays `0.1.0` across every source
rebuild, so it cannot tell two binaries apart. A list of named host features
was rejected because every module would have to enumerate them and every
binary would have to keep a registry in step; one integer is one comparison,
and two branches that both raise it conflict on one line when they merge.
`apiVersion` remains the manifest format version. A module without
`minRuntime` runs on every revision.

A binary never activates a module whose `minRuntime` is above its own
revision. The check reads the raw manifest before the typed parse, because a
manifest written for a newer runtime may not parse at all on an older one, and
it runs in the one loader behind startup discovery, hot reload and
watcher-triggered graph reconcile, package install and update, profile
switches, the CLI and the language server. The result is typed
(`ModuleManifestError::RuntimeTooOld`, and
`InstalledModuleGraph::runtime_incompatibilities()` with the module, the
required revision and what the graph did):

| Case | Effect |
| --- | --- |
| The running shell had loaded an earlier version (`held`) | That version stays in the graph with its manifest. Its mounted components keep running and are not recompiled from the changed source; a provider that restarts runs the script it was last started with. Graph diagnostic `module_runtime_held`. |
| Nothing was loaded: startup, or a module new to this process (`excluded`) | The module is left out, like one with an invalid manifest. Graph diagnostic `module_runtime_incompatible`. |
| A held module must compile or start something this process never ran | Refused: the catalog reports a `compatibility` diagnostic for that component, and a provider candidate fails with `runtime_held`, which rejects a profile switch that needs it. |
| `mesh install` / `mesh update` / `mesh.packages.install` of such a module | Refused by a binary below the requirement; nothing is written. |

A profile whose composition is left out this way has nothing to start: the
shell enters recovery and the error names the runtime revision the composition
needs.

For a module installed through the content store, the held version's files
are still on disk under their own digest and are what the graph points at.
For a module edited in place the earlier source is gone, which is why a held
module is limited to what this process already compiled or started.

What fixes it depends on the binary on disk, which may be newer than the
running process (the usual case after a rebuild or a package upgrade). While
any module waits, the shell checks the file it was started from at most every
five seconds, when the event loop runs. An unchanged file is this process. A
replaced one is asked once with `mesh-shell version --json`, which loads no
module, and has one second to answer. Each waiting module then has a
`remedy`: `restart` when the installed revision is high enough, `update`
when it is not or the binary reports no revision.

Both results are published by core ([§5.4](#54-core-provided-interfaces)):
`mesh.packages.runtime` carries the revisions, the waiting modules and their
remedies, and `mesh.diagnostics` carries one `compatibility` issue per module
so existing diagnostics UIs show it without knowing about it. The prompt is
module UI: Settings → Diagnostics shows a Restart button on an issue whose
remedy is `restart`, and Glass notifications toast it. Restarting is only ever
a user request: `mesh.packages.restart_shell` or `mesh-shell ipc
shell:restart` runs the normal shutdown and then executes the binary on disk
with the original arguments, in the same process id.

Mapping these results to the per-module health record
([02 §5](02-installation.md#5-health)) is target work; the typed list on the
graph is its input.

### 3.6 Compositor support (`mesh.compositors`)

**Status: shipped.**

A module states what it needs from the compositor it runs under. Keys are
lowercase compositor names (`hyprland`, `sway`, `niri`); `*` covers those not
named.

```json
{ "mesh": { "compositors": {
    "hyprland": {
      "version": ">=0.57, <0.58",
      "plugins": [
        { "name": "mesh-titlebars", "required": true,
          "reason": "Draws the title bars.",
          "homepage": "https://example.org/titlebars",
          "packages": { "nixos": "mesh-titlebars" },
          "install": "./install" }
      ]
    },
    "*": { "support": "partial", "notes": "Windows keep their own title bars." }
} } }
```

`support` is `full` (default), `partial` or `none`. A plugin with
`"required": true` is one the module is broken without; the rest are
recommendations. `homepage` is `https://` and `install` is one line. Both are
shown to the user. MESH does not install or load plugins from this field, and
an unsupported compositor does not block activation. The compositor provider
names the plugins the current desktop lacks in `mesh.compositor`'s
`missing_plugins` and notifies once per desktop.

What a module wants *from* the compositor's look goes elsewhere: themes state
`--window-*` tokens ([04 §2.1](04-styling.md#21-semantic-token-contract)) and
compositions seed the provider's `shell_window` and `shell_rules`, both in the
[typed vocabulary](../guides/compositor-integration.md#window-rules) of
`mesh.compositor` rather than in a compositor's own syntax.

### 3.7 Library listing

**Status: shipped.** `description`, `license`, `keywords`, `homepage` and
`screenshots` (module-relative PNG, JPEG or WebP files; the first is the cover)
describe a module in the [library](02-installation.md#6-the-module-library).
`"private": true` keeps it out.

## 4. Interfaces

**Status: shipped** for the registry, inline and external JSON contracts, keyed
external declarations, type/event validation, runtime proxy typing, LSP
contract completions, and relationship metadata. Substantial interface modules
may move the same JSON contract object to a separate `contract.json` referenced
by `module.json`; tiny contracts may remain inline. This reduces manifest noise
without adding another language or execution model. **Target:** generated
provider stubs, mocks, standalone documentation, and compatibility reports.

An interface is a named, versioned declaration of:

- **State fields** — readable values exposed through the proxy.
- **Methods** — request/response commands routed to the active provider.
- **Events** — typed channels owned by the active provider.
- **Types** — shared structs used by state, methods, events.
- **Consumer capabilities** — what a *consumer* needs to read/control it. The
  compiled contract may declare `capabilities.read`, per-event
  `capabilities.events`, and per-method `capabilities.methods` requirements;
  these policies are authoritative for custom interface names and are checked
  at activation, proxy creation, delivery, subscription, and dispatch. A proxy
  decides its method grants when acquired; dispatch checks again because it
  also serves callers without a proxy, such as core-triggered calls.
- **Shared props** — user preferences that survive provider swaps
  ([08 §4](08-settings.md)).

Luau components from revision 6 and backend providers can query
`mesh.service.has_capability(id)` for a single exact capability in their
own activation. Unknown or absent grants return false. This lets UI explain
an unavailable action before a gesture. A query neither grants access nor
changes the proxy and dispatch checks.

Interface modules are data-only packages. The shipped representation carries
the contract inline:

```json
{
  "name": "@mesh/audio-interface",
  "version": "1.0.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "interface",
    "interface": {
      "name": "mesh.audio",
      "version": "1.0",
      "domain": "audio",
      "relationship": "base",
      "contract": {
        "state": {
          "available": "boolean",
          "percent": "float",
          "muted": "boolean"
        },
        "methods": {
          "set_volume": {
            "signature": "(device_id: string, percent: float) -> Result",
            "coalesce": { "key": ["device_id"] },
            "stateBinding": { "field": "percent", "fromArg": "percent" }
          },
          "set_muted": {
            "signature": "(device_id: string, muted: boolean) -> Result",
            "coalesce": { "key": ["device_id"] },
            "stateBinding": { "field": "muted", "fromArg": "muted" }
          }
        },
        "events": { "VolumeChanged": { "device_id": "string", "level": "float" } },
        "capabilities": {
          "required": ["service.audio.read"],
          "read": ["service.audio.read"],
          "events": { "VolumeChanged": ["service.audio.read"] },
          "methods": {
            "set_volume": ["service.audio.control"],
            "set_muted": ["service.audio.control"]
          }
        }
      }
    }
  }
}
```

**Shipped — backend delivery.** Full state snapshots are replaceable while
queued for the same provider incarnation. Command results, named events and
lifecycle notifications remain ordered and separate adjacent snapshots.
The backend-to-shell queue applies backpressure when its ordered backlog
fills.

**Shipped — command coalescing.** A method may declare
`"coalesce": { "key": ["device_id"] }` to replace queued invocations only when
all named top-level arguments match. Key names must be unique declared method
arguments; unknown or repeated names reject the contract. Values retain their
JSON types and compound structure. A missing key argument disables coalescing
for that invocation; an explicit `null` is a value. Core never infers identity
from domain-specific argument names.

Omitted/`false` disables coalescing. `true` is supported as shorthand for
`{ "key": [] }`, one key for the whole method. Use coalescing only for idempotent
setters, never relative or accumulating commands. The shell throttle and backend
queue use the same declared keys; backend queues additionally separate backend
identities. Replaced calls settle as `superseded`. Changing a method's key is a
breaking behavioral contract change, reflected in compiled metadata, behavior
fingerprints, compatibility diagnostics and generated documentation.

The method's return type describes provider results. Transport outcomes such as
`superseded`, `timed_out` and `cancelled` retain their status and error payload
for callers regardless of the method's declared return type. So does a
`failed` call: a handler that raises, arguments the backend refuses and a
result that does not match the return type all reach the caller with the
result `{ ok = false, error }` and the original message, and a provider may
answer a failure with `{ ok = false, error? }` itself. Any other answer to a
failed call must match the return type.
Returning Luau `nil` for a declared optional result produces a null result.

The external form keeps `module.json` canonical:

```json
{
  "name": "@mesh/audio-interface",
  "version": "1.0.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "interface",
    "interface": {
      "name": "mesh.audio",
      "version": "1.0",
      "contract": "contract.json"
    }
  }
}
```

**Shipped — compact contract form.** Inline and external contracts use the
same keyed objects; there is no list form:

- `state` maps a field name to a type string (`"percent": "float"`), or to
  an object with `type` and optional `description`, `minimum`, `maximum` and
  `default`.
- `methods` maps a name to a signature string,
  `"(device_id: string, percent: float) -> Result"`, or to an object with
  `signature` and optional `coalesce` and `stateBinding`. Argument order is
  call order; `-> Type` is omitted for a method without a declared return.
- `events` maps an event name to its payload, a field-to-type map.
- `types` maps a PascalCase name to its field-to-type map.

Every declared name (state field, method, argument, event, payload field,
type and type field) must be a Luau identifier that is not a keyword, because
consumers read members as `service.name` and tooling generates declarations
from them. A state field, method or event cannot be named `state`, `events`
or `supports`, or start with `__mesh_`: the service proxy owns those members
(`service.state` is the whole state table, `service.events` the event
channels, `service:supports(feature)` the feature check), so such a
declaration is rejected when the contract compiles. An optional argument (`T?`) may be omitted only when no required
argument follows it. Adding a trailing optional argument is additive; removing
any argument, optional or not, is breaking. Adding a required field to a named
type that a method argument reaches, directly or through other named types, is
breaking because existing callers omit it; elsewhere a new field is additive.

Object key order carries no meaning (manifests parse into sorted maps), which
is why ordered method arguments live in the signature string. Contracts also
declare capabilities and optional features. Tooling compiles inline and
external forms into the same
canonical `InterfaceContract` representation. Runtime validation and LSP
completion use its strict Luau field, argument, return, and event-payload types.
Services without a validated contract have no service-member suggestions;
backend return fields and synthetic callback APIs are not inferred.
**Shipped — one schema, many generators.** The compiled contract is the only
source for every generated artifact; no generator re-reads `module.json`.
`mesh-shell types [<interface>...] [--out <dir>] [--target <name>]` writes one
file per contract: `luau` (default; consumer declarations, `<interface>.d.luau`),
`luau-provider` (provider stub), `luau-mock` (state and method returns that
satisfy the contract — defaults, in-range numbers, empty arrays, required record
fields — with any value it cannot construct, such as a required blob or frame, listed at
the top and raised as an error by its method), `rust` (provider bindings: identity
and fingerprint constants, serde types for named types, state and event
payloads, a `Provider` trait and a `dispatch` function over the call's argument
object), `descriptor` and `docs`. The descriptor is the language-neutral JSON
form for tools outside the workspace: structured type references, per-member
capability policy and feature, and hex fingerprints, versioned by its
`descriptor` revision. A contract name that cannot map to a distinct Rust
identifier fails Rust generation with a diagnostic. Compatibility reports are
generated by `mesh-core-service` but have no CLI yet.

**Shipped contract requirement.** Every runnable service has an explicit typed
contract, inline or external. A provider whose interface has no valid contract
is never selected or bound: the graph reports `missing_interface_contract` for
it, required consumers are blocked, and the service catalog creates no
contract-less binding.

- **Shipped — optional features.** A contract groups optional members into
  named features, `"features": { "per-app-volume": { "description": "…",
  "members": ["apps", "set_app_volume", "AppsChanged"] } }`. Names are
  lowercase words joined by `-`; members are declared state fields (which must
  have optional types), methods or events, each in at most one feature. A
  provider lists what it supplies in `implements[].features`; an undeclared name is the graph diagnostic
  `unknown_provider_feature`. A missing feature never makes a provider
  ineligible. Consumers call `svc:supports(name)`, which is false without a
  provider. A method of an unsupported feature returns `{ ok = false, error }`
  without dispatch, its state fields read nil, and its events never fire; the
  shell rejects state fields and events of features the provider did not
  advertise with `service_contract_warning`. A feature over new members is an
  additive contract change; gating existing members, or removing a feature, is
  breaking. Generated consumer types include `supports`.
- **Provider eligibility.** Profile activation and graph selection use the
  same version rule: an explicit offered version must equal the declared
  contract version, and that version must satisfy the consumer's requirement.
  An omitted offered version adopts the declared version. Matching a consumer
  range alone does not make a different contract version eligible.
- **Type grammar.** Every `type`/`returns` expression is validated at graph
  build: primitives (`string`, `int`, `float`, `boolean`, `blob`, `frame`, `object`,
  `any`), PascalCase named types declared under `contract.types` (plus the
  builtin `Result`, `{ ok: boolean, error: string? }`, which a contract cannot
  declare again), with `[]` (array) and `?` (optional) suffixes. Invalid
  expressions or references to undeclared types produce
  `invalid_interface_contract` diagnostics, and the interface's providers
  cannot be activated.
- **One owning declaration.** Shared domains are published as independent
  `interface` modules. Providers implement them and depend on the owning module.
  A backend may declare a private interface under `mesh.interfaces[]` in its
  publisher namespace (`@alice/weather` may declare `alice.weather`). Each name
  has exactly one enabled declaring module. Duplicate standalone, inline, or
  mixed declarations are graph errors, including identical copies; provider
  priority never selects a contract.
- **Namespace provenance.** Service and extension-point declarations in
  `mesh.*` require assessed `core` distribution provenance. A module name alone
  does not grant this right; local/community/verified sources cannot claim the
  standard namespace even with an `@mesh/` id. Other declarations use the
  publisher's dotted namespace. These publication rules grant no host powers.
- **No untyped fallback.** A backend that implements an interface nothing
  declares, or whose declaration has no contract, is not a provider. Interface
  modules without a contract report `missing_interface_contract`, as does each
  provider of such an interface.
- **State ranges and defaults.** A state field may declare `minimum` and
  `maximum` (`int`/`float` only) and a `default` that matches its type and
  range. The compiled contract normalizes every provider snapshot before it is
  stored: absent fields with a default are filled, numbers are clamped into
  range (an `int` stays integral), and anything else that violates the
  contract rejects the snapshot with a `service_contract_warning`. Frontends
  therefore read range-checked values. Before a service publishes state (or
  when no provider is installed, for an optional or a required service; see
  §5), its proxy reads `available` as `false` and each field as its default,
  and `require` and static imports return that proxy instead of raising. Widening or dropping a range, or
  dropping a default, is a breaking contract change; narrowing is additive.
- **Shipped — every required state field has a default.** A required field
  without one would read nil before the first publication, which its type
  does not allow; `mesh-shell doctor --contracts [--json]` warns about each.
  A default is the provider's empty state: `false`, `0`, `""`, `[]` or `{}`,
  or a neutral value of the domain (`media.playback_state` `"stopped"`,
  `network.kind` `"none"`, `wm.active_workspace` `1`). Where a provider
  reports no value as zero (`power.time_remaining_minutes`), the default is
  that zero. A field keeps nil, typed `T?` with no default, only where
  "not reported" differs from any value: optional `system` sensors and
  `net_history`, optional `weather` forecast figures and `daily`,
  `wm.active_window`, `surface-geometry.compositor_refraction`. Consumers
  read defaulted fields directly (`audio.percent`, not `audio.percent or 0`)
  and check `available` to tell published data from the default. `available`
  itself declares no default: it reads `false` while no provider has
  published, and `true` once one has unless the payload says `false`. The
  shipped contracts declare a default for every other required field.
- **Reactive command state.** A method may declare
  `"stateBinding": { "field", "fromArg" }` or
  `"stateBinding": { "field", "toggle": true }`: on successful dispatch the
  shell updates that field in the interface's canonical shared state,
  publishes it to every observer, retains it across stale provider snapshots,
  and releases the pending binding when the provider confirms the value or
  completes the call. A written number is clamped into the field's
  `minimum`/`maximum` first, as a provider's value is; the provider still
  receives the argument the caller passed. After completion the provider's own value wins, so a
  volume the device rounds or clamps shows what the device took. A value that
  only repeats what the field held before the write may predate it, so the
  written value stays until the provider's next snapshot.
  A failed write restores the value of the last earlier write that can still
  reach the provider, or the provider's value. A coalesced write that a newer
  call supersedes publishes nothing, so observers of a drag see each step once.
  A hidden observer can issue shell requests from an effect on an optimistic
  change or its rollback. The shell schedules these requests with the observer’s
  identity and generation, as it does for provider updates.
  Use this only for values the provider can confirm exactly. For example,
  `mesh.audio.toggle_mute` reads back the resulting mute state even with an
  active monitor. Another client can toggle between observation and dispatch,
  so the shell cannot predict the result. Explicit `set_muted` still binds
  the requested value and reads it back after the write. A continuously
  advancing observation such as media playback position remains provider-owned;
  its control method does not declare a `stateBinding`. Consumers may preview
  a requested value locally while awaiting the provider's next observation.
- **Shipped — blobs.** A `blob` value is a `mesh-blob:sha256-…` handle to
  immutable image bytes the provider registered with `mesh.blob.put`; bulk
  bytes never travel in state. A state snapshot pins the handles it references
  and is rejected if it references one its provider did not register;
  unreferenced blobs are released at the second publication after their
  `put`, and all of a provider's blobs on stop or restart. The snapshot the
  shell last accepted holds a lease on its blobs until a replacement is
  accepted, so a rejected or abandoned snapshot, or a restart, cannot release
  bytes consumers still show. `<image src>`
  accepts handles; decoding is asynchronous and repaints only consumers. Rust
  bindings type the field `BlobHandle`, Luau as `string`, and the descriptor
  as kind `blob`. See [backend host APIs](../modules/backend-events.md#blobs).
- **Shipped — provider-owned CPU frames.** A `frame` value is an opaque
  handle to the latest pixels in one backend generation's channel. A
  provider publishes tightly packed RGBA8 pixels with `mesh.frame.publish`
  and advertises the handle through service state. Only that generation can
  publish into or advertise its channel. The handle stays stable across
  updates and `<image src>` repaints its consuming component independently
  of state changes. Closing the channel or stopping its owner retires the
  handle. Rust bindings use `FrameHandle`, Luau uses `string`, and the
  descriptor uses kind `frame`. See [live frames](../modules/backend-events.md#live-frames).
  Core-owned window previews use the same element with a restricted audience.
  See [window capture](#window-capture).
- Do not put provider identity (`source_module`) in contract state — that is
  runtime metadata.

**Shipped standard domains.** `@mesh/wm-interface`, `@mesh/power-interface`
and `@mesh/brightness-interface` own `mesh.wm`, `mesh.power` and
`mesh.brightness`; their contracts remain available with no provider enabled.
The Hyprland, UPower and backlight providers depend on these modules and do not
redeclare them.

`mesh.wm` 1.1 treats workspace `id` as an opaque provider-local integer, stable
for that workspace's lifetime, rather than a position or a numeric name.
Providers normalize native IDs into exact Luau/JSON integers when necessary.
`active_workspace` and `focus_workspace(id)` use that same identity. Workspace
`name` is a display label and may be non-numeric; `windows` is the count.
Optional `index` is a numeric label/display position and may change independently
of ID; `output` names an output or is nil when unassigned. Optional `visible`
means active on its own output, while `focused` means globally focused by the
default seat; several outputs can have visible workspaces at once. Optional
`urgent` carries attention state. Omitted metadata means unknown, not false.
Consumers render the provided records and pass their IDs, rather than inventing
1-based IDs. The shipped bar follows this rule and the Hyprland adapter preserves
named workspace IDs, output and focus metadata, using names for native dispatch.
Its normal workspace list excludes compositor-specific special workspaces.
It consumes structured data through the bounded `mesh.json.decode` host API;
the parser performs no I/O and service normalization stays in Luau.

This distinction follows [niri's workspace model](https://docs.rs/niri-ipc/latest/niri_ipc/struct.Workspace.html)
(stable ID versus output-local index and active/focused flags) and
[Sway's IPC contract](https://github.com/swaywm/sway/blob/master/sway/sway-ipc.7.scd)
(named workspaces, output, visible/focused flags and tree node IDs). These are
contract compatibility checks; niri and Sway provider modules remain unshipped.
Hyprland's [workspace selectors](https://wiki.hypr.land/Configuring/Basics/Dispatchers/)
require named workspaces to be addressed by name rather than their negative
internal IDs.

`mesh.wm` 1.3 adds the optional feature `window-list`: `windows`, the open
windows with the most recently focused first, and `focus_window(id)`. A window's
`id` is an opaque provider-local string, `app` is its application ID or class,
`workspace` a workspace `id` (which may name one left out of `workspaces`), and
`focus_order` its position, 0 being the most recent. `focused` is false for
every window when none has keyboard focus. `windows` is nil when the provider
lacks the feature or cannot read the list, and empty when no window is open.
`focus_window` accepts only a listed ID. The Hyprland provider needs
`net.socket` for both; it answers a burst of window events with one query after
50 ms and publishes changes of titles alone at most every 500 ms.

`mesh.wm` 1.4 adds optional geometry to a listed window: `x`, `y`, `width` and
`height`, its rectangle in the compositor's logical layout coordinates (the
space `mesh.display` positions outputs in), and `floating`. A provider that
does not know them leaves them out, and consumers must cope with that. The
Hyprland provider reads them from the same window query, so they cost no
further request; Hyprland reports no event for a window that is only moved or
resized, so such a rectangle is current as of the last window, focus,
fullscreen or floating event, or the 30 s safety poll.

`mesh.wm` 1.5 adds the optional feature `window-actions`: `minimize_window(id)`
and `close_window(id)`, which like `focus_window` accept only a listed ID, and
`minimized` on a listed window. A minimized window stays in `windows`, is shown
on no workspace, and returns to the workspace in view when `focus_window` is
called with its ID. Hyprland has no minimized state, so its provider parks such
a window on the special workspace `minimized`.

The optional `mesh.surface-geometry` 1.1 service reports layer rectangles in
output-local logical pixels, with an output connector, layer namespace and
client PID. Each rectangle may carry its layer-shell level (`background`,
`bottom`, `top` or `overlay`) and stacking position within it, and `compositor_refraction` states whether the
compositor refracts the desktop behind layer surfaces itself; the Hyprland
provider sets it while the hyprglass plugin is loaded. Readers use `service.surface-geometry.read` to observe the latest
snapshot or request a refresh. The glass composition selects the Hyprland
provider. It listens for layer and monitor events and converts Hyprland global
coordinates using each monitor’s logical origin. Wallpaper placement and
refraction on reserved layers use this service as described in [04 §11](04-styling.md#11-liquid-glass-backdrop-filter-refract).

### 4.1 Versioning

Interfaces follow semver. Major = breaking (prefer a new name, `mesh.audio.v2`,
so old consumers keep working); minor = additive; patch = clarification. The
graph-derived resolved service catalog binds each consumer request to one
compatible `(interface, contract version, provider version, operation-policy
fingerprint)` tuple for the active graph generation. A backend may advertise
several versions during migrations; the catalog keeps those immutable records
while exposing only the graph-selected compatible binding to a consumer.
Consumers request ranges (`require("mesh.audio@>=1.0")`).

### 4.2 Relationships & domains

Anyone may ship a new interface — the core never blocks independent contracts.
`mesh.interface.domain` groups related interfaces;
`mesh.interface.relationship` states intent: `base` (broad shared contract),
`extension` (builds on another via `extends`), `independent` (deliberately
different model; give a `reason`). When an enabled independent interface
shares a domain with a base one, the graph records soft "consider extending"
guidance — discoverability pressure, never a load error.

### 4.3 Extension points — UI contracts

**Status: shipped.**

A service interface lets a frontend depend on a *contract* instead of a backend
module id. An **extension point** is the same idea for UI: a named, versioned
contract naming a region one module renders and other modules fill.

Extension points are declared by `interface` modules, for the same reason
service contracts are — they are data, they are versioned, and both sides must
depend on the contract without depending on each other. An interface module may
declare extension points, a service contract, or both.

```json
{
  "name": "@mesh/shell-ui-interface",
  "version": "1.0.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "interface",
    "extensionPoints": {
      "mesh.settings.page": {
        "version": "1.0",
        "multiple": true,
        "props": { "namespace": "string", "title": "string", "icon": "string?" }
      }
    }
  }
}
```

A **host** declares which points it renders and lays them out. Hosting is
explicit and versioned because a host renders another module's UI inside its own
surface — a trust decision, never an inference:

```json
"hosts": { "mesh.settings.page": { "version": ">=1.0", "layout": "column" } }
```

```html
<slot extension-point="mesh.settings.page" />
```

Hosts may also expose a contract as named customizable slots. These slots use
explicit composition/profile placement instead of automatically rendering every
contribution. The host record contains a slots map whose keys are stable local
names and whose defaults are stable source-module-id:contribution-id
references. Markup addresses the same record with a static name,
extension-point, and customizable mode.

A customizable slot name is unique in its component entry and must have a
matching host record. Existing slots remain automatic unless explicitly marked
customizable.

A **contributor** names the point, never the host:

```json
"provides": {
  "extensionPoints": {
    "mesh.settings.page": [
      { "id": "audio", "entry": "src/settings.mesh", "order": 100,
        "props": { "title": { "t": "audio.settings.title", "fallback": "Audio" } } }
    ]
  }
}
```

Rules:

- **Contract names, never module ids.** `mesh.settings.page` is valid;
  `@mesh/settings:custom-settings` is rejected. Replacing the settings frontend
  must not break every contributed page.
- A contribution's `entry` is a `.mesh` component compiled as an **alternate
  root of the contributing module**: its own execution environment, resolved
  capabilities, and settings namespace, rendered inside the host's tree.
  Current contexts may share a thread-owned VM; this does not expose their
  private environments or grant the host's capabilities. A broken contribution
  gets the bounded error placeholder (§8) and cannot blank its host.
- A contribution resolves into **every** enabled host of that point. Two
  settings frontends both receive the pages; that is correct, not a conflict.
- Render order is `(order, source module id, contribution id)` — deterministic
  across rebuilds.
- `multiple: false` means at most one contribution; more is
  `extension_point_overfilled`, and only the first in render order is
  rendered. The check runs after composition overrides, so a composition
  chooses the winner by suppressing or ordering the others.
- A host's `version` must be a valid range; an invalid range is a manifest
  error, and resolution fails closed on any range it cannot parse.
- Contribution props are typechecked against the declaration using the same
  type grammar as service contracts (§4). A declaration whose prop type does
  not parse is a manifest error.
- **A contribution creates no dependency edge on the host.** The edge terminates
  at the contract, so a host that itself depends on a contributor is not a
  cycle. Module-keyed slots made that adapter pattern unloadable.

Diagnostics: `unknown_extension_point`, `extension_point_version_mismatch`,
`invalid_extension_point_props`, `extension_point_overfilled`, and the
informational `unhosted_contribution` (a valid state when the host is installed
but not composed).

### 4.4 Events — one communication primitive

Methods are request/response. **Everything asynchronous is a typed event on a
named channel.** There is no second messaging mechanism.

- **Owned channels** are declared inside an interface; only the active
  provider publishes; payloads validate against the contract. Frontends
  subscribe via direct named channels on the proxy
  (`audio.VolumeChanged:on(fn)`).
  For example, `mesh.notifications` 1.2 publishes `PopupShown { id, silent }`
  once for each new visible notification. Replacements and history snapshots
  produce no arrival event. Sender silence, do-not-disturb and app muting
  silence the cue, including for critical popups that stay visible.
  Version 1.3 adds `snooze(minutes)` for 1–1440 whole minutes. The
  `dnd_until` state field reports the expiration as Unix seconds or zero
  when untimed. Calling `set_dnd` cancels any current deadline.
- **Shell requests** are typed host calls, not channels. **Shipped:**
  `mesh.shell.show_surface`, `hide_surface`, `toggle_surface`, `hide_popover`,
  `activate_popover`, `set_surface_role`, `toggle_surface_role`,
  `promote_widget`, `demote_widget`, `set_widget_role` and
  `position_surface`, plus `mesh.locale.set`, `mesh.locale.set_hour_cycle`,
  `mesh.locale.set_first_day` and the `task` library. Each
  validates its arguments and the `shell.surface` (or `locale.write`)
  capability at the call and raises a Luau error there; the request reaches
  the shell as a typed effect with no JSON payload. Publishing one of the
  removed `shell.*` surface, locale or scheduler channels raises an error that
  names its replacement, and the module scan reports
  `removed_shell_event_publish`. Interface-domain commands must go through the
  interface proxy, not raw channel publishes
  (`raw_interface_domain_event_publish` diagnostic); unknown `shell.*`
  publishes report `unknown_shell_event_publish`.
  For a layer drawer opened by `show_surface` during pointer motion, the shell
  records the activation point. The trigger and drawer can request
  `hide_popover(id, { defer = true })` on pointer leave. Moving inside the
  polygon joining that point to the drawer's input rectangle renews the
  400 ms grace period. Entering the drawer cancels dismissal. If coordinates
  are unavailable across a Wayland surface gap, the deadline still applies.
  Explicit `hide_surface` bypasses the grace period.

  The remaining `shell.*` channels carry **debug requests only**. Changing composition
  or configuration is not a shell channel: those are methods on core-provided
  interfaces (§5.4), because mutations need typed arguments, operation-specific
  authorization, and an acknowledged success or rejection. Typed asynchronous
  events remain suitable for reporting changes; a fire-and-forget shell publish
  is not a substitute for a management transaction.

Static analysis of `.mesh`/`.luau` sources checks emitted events against the
provider's contract (`undeclared_interface_event_emit`) and static frontend
subscriptions against consumed contracts
(`undeclared_interface_event_subscription`). Runtime delivery validates
declared payload schemas and drops invalid events with a
`service_contract_warning` diagnostic. Dynamic event names stay runtime-only.

## 5. Providers and the root graph

**Status: shipped.**

This section describes the current repository graph. Named shell profiles in
§5.2 are the shipped composition model.

Backends declare provider records:

```json
"implements": [{
  "interface": "mesh.audio", "version": "1.0",
  "baseModule": "@mesh/audio-interface",
  "provider": "pipewire", "label": "PipeWire", "priority": 100
}]
```

The **root graph** (`config/module.json`) is decisions-only. The installed set
auto-discovers from `modulesDir` (each module's own manifest declares its name
and kind); the root file holds only what is genuinely the user's choice:

```json
{
  "mesh": {
    "schemaVersion": 1,
    "modulesDir": "../modules",
    "installDir": "modules",
    "host": "@mesh/host-hyprland",
    "disabled": ["@mesh/text-selection-proof"],
    "providers": { "mesh.audio": "@mesh/pipewire-audio" },
    "layout": { "entrypoint": "@mesh/navigation-bar:main" }
  }
}
```

- Since runtime revision 6, optional `mesh.host` names a composition that
  supplies machine service defaults (§5.2). With no active profile, explicit
  root `mesh.providers` entries override those defaults. With a profile,
  the profile and its shell own provider overrides (§5.3).
- Since runtime revision 7, optional `mesh.readOnlyRoots` lists absolute
  directories supplied by another package manager. Its default is empty.
  Each directory may be a module, a bundle or a collection of either.
  [Distribution roots](02-installation.md#distribution-roots) join the
  catalog before activation. Their modules use the same profile, trust,
  compatibility and permission rules as local sources.
- Since runtime revision 8, optional `mesh.installDir` selects a writable
  package tree below the graph directory. With it, MESH discovers both trees
  and treats `modulesDir` as the original distribution for package operations.
  The two trees must be separate, and module IDs cannot overlap. Only the
  original distribution can supply the reserved `@mesh` scope. This split
  requires automatic discovery. Omitting `installDir` keeps the single-tree
  behavior. See [distribution roots](02-installation.md#distribution-roots).
- In a root without an active profile, a discovered module is enabled unless
  listed in `disabled`.
  Shipped UI modules, including the debug inspector, follow the same activation
  and capability rules: disabled modules are not compiled or mounted and receive
  no runtime capability grants.
- **Shipped — demand-driven providers.** `implements[].demand` is `"always"`
  (default) or `"consumers"`. A `"consumers"` provider is started as usual
  but polls only while its interface has consumers: a visible surface whose
  template reads it, any non-quarantined component that reads it outside
  template evaluation (effects, tasks, handlers, top-level script) or
  subscribes to one of its events, a component without an observation
  summary, or a shell subsystem that uses it from Rust (layer geometry). Rising demand is delivered at once and
  requests an immediate `on_poll`; falling demand waits a 10-second grace
  period. Each change calls the optional `on_demand(self, active)` and is
  readable as `mesh.service.has_consumers()`, which is the starting value
  inside `start(self)`; before the first consumer report every interface
  starts with demand. The provider closes its own streams and timers; core
  only suspends the poll tick. Commands, optimistic `stateBinding` writes,
  supervision, quarantine and capability checks are unchanged, and a
  provider that did not opt in always reads `has_consumers()` as `true`.
  State is the last snapshot until the first poll after demand returns. An
  `on_demand` failure is reported as a callback failure and counts toward no
  failure streak. The debug inspector's backend runtime message names the
  current demand and its holders. Bundled opt-ins: `nmcli-network-details`,
  `timedatectl-time`, `proc-system`, `sysfs-hardware`, `device-info`,
  `wallpaper-directory`, `wpctl-audio-devices`, `hyprland-display`,
  `hyprland-input`, `atspi-accessibility`, `bluetoothctl-bluetooth`, `power-profiles-daemon`,
  `hyprland-keybinds`, `cava-visualizer`, `ics-calendar`, `modern-insights` and `coinbase-quotes`. Display and input still restore
  stored preferences at startup without a consumer. The spectrum clears
  when its helper stops on falling demand. The language server provides
  completion and hover help for `mesh.service.has_consumers()` and
  `on_demand(self, active)` in standalone Luau provider files.
  **Target:** starting and stopping a provider's runtime on demand.
- A sole enabled backend implementing an interface is **auto-selected**.
  An explicit `providers` entry can also request startup or select among
  several implementations.
- An explicit nonempty `modules` map replaces discovery within `modulesDir`.
  Independently selected distribution roots still contribute their modules.
  In a root without an active profile, `disabled` also applies to them.
- The graph keeps all installed providers visible, validates the selection,
  surfaces failures through health ([02 §5](02-installation.md)), and
  preserves contract-level props across provider swaps.
- Preference values (active theme/mode, pack chains, locale) live in the
  **settings store** ([08](08-settings.md)), not the root graph. The root
  graph owns module-graph decisions; settings own look-and-feel values.

### 5.1 Multiple instances of a UI module

**Status: target.**

Module identity is not the only surface identity. The root graph may declare
named instances with the `module-id#instance-id` key form:

```json
"layout": {
  "entrypoint": "@mesh/navigation-bar:main",
  "instances": {
    "@mesh/navigation-bar#top":    { "surface": { "anchor": "top" } },
    "@mesh/navigation-bar#bottom": { "surface": { "anchor": "bottom" } }
  }
}
```

A bare module reference means the implicit `#default` instance. The instance
key scopes surface bookkeeping, the settings namespace (per-instance props,
[08 §3](08-settings.md)), and `self.storage`. No new mechanism — the existing
per-instance scoping keys on.

### 5.2 Composition modules

**Status: shipped.**

A profile alone is a config file: no version, no dependencies, no lock entry,
no capability review. A **composition module** is a profile that is also a
module, so a whole shell family can be installed, published, pinned, updated,
rolled back, and forked with the machinery modules already have.

```json
{
  "name": "@alice/desk",
  "version": "2.1.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "composition",
    "extends": "@mesh/desk",
    "uses": {
      "modules": { "@mesh/navigation-bar": "^3.0.0" },
      "sources": {
        "@mesh/navigation-bar": { "git": "https://github.com/mesh/navigation-bar", "ref": "v3" }
      }
    },
    "compose": {
      "roots": {
        "@mesh/navigation-bar#top": { "module": "@mesh/navigation-bar",
                                      "surface": { "anchor": "top" } }
      },
      "providers": { "mesh.audio": "@mesh/pipewire-audio" },
      "resources": { "theme": "@alice/desk-theme", "icons": ["@mesh/icons-default"] },
      "slots": {
        "mesh.settings.page": {
          "replace":  { "@mesh/audio": "@alice/desk-audio-page" },
          "suppress": ["@mesh/navigation-bar"],
          "order":    ["@alice/desk-audio-page", "@mesh/network"]
        }
      },
      "settings": { "shell": { "i18n": { "locale": "en-US" } } }
    }
  }
}
```

Rules:

- **A composition binds; it never owns.** It selects a provider, it does not
  contain one. Backends are effectively machine singletons while compositions
  are swappable, so a family that owned its audio backend would restart audio on
  every switch. Durable service data stays shared; configuration stays scoped.
- **A composition holds no privilege.** `mesh.uses.capabilities` on a
  composition is a hard error. It can only select among what its members already
  declare; install shows the union of the closure as a capability diff. Without
  this a composition becomes the privileged layer replaceable modules exist to
  avoid.
- A composition declares no `entry`, no `mesh.surface`, and no `mesh.implements`.
- **A root may say what it is to the user.** `roots.<id>.role` accepts
  `dock`, `panel`, `notifications`, `dashboard` and, since runtime revision 5,
  `wallpaper`. Other values are manifest errors. A UI module declares a default
  in `mesh.surface.shell_role`. A composition or profile can override it for
  each root. The separate `mesh.surface.role` selects the protocol role.
  A `dock` is the bar or rail that responds to the user's dock preference.
  A `panel` is another edge bar. A `wallpaper` root paints the chosen
  `mesh.theme.backdrop_image` on the desktop. When `mesh.theme.backdrop_ready`
  is false the root paints its own fallback. Pickers and lock screens do
  not declare this role. A module with several views can declare it on just
  the desktop instance. The role grants no capabilities and does not change
  the protocol layer. No role is inferred from geometry or a module ID.
- **Placement order.** A root's anchor is the module's `mesh.surface`, then the
  composition's placement (`settings.<id>.surface`, then `roots.<id>.surface`),
  then the user's layout preferences
  ([08 §1.2](08-settings.md#12-user-layout-preferences)), which may mirror the
  composition's side anchors around its `dock`, then the placement the user
  wrote for that root in the profile, which always wins.
  `compose.settings.shell.layout` is a validation error.
- **A layout may write context.** `compose.context` is an object of context
  keys ([04 §6.1](04-styling.md#context-rules-context)) written at every surface
  root over the design language's and the user's, such as
  `{ "density": "compact" }` for a dense bar layout. A derived composition's
  keys replace its base's one by one. An unknown key or value is a manifest
  error.
- **A composition recommends a theme; it never sets one.** `resources.theme`
  (a theme module id) applies only while the user has not chosen a theme, so
  switching shells keeps the user's theme. `compose.settings.shell.theme` is a
  validation error. A profile may still pin a theme in its own settings
  ([08 §1.1](08-settings.md#11-profile-scope)).
- `resources.themeBinding` states how the shell relates to that theme.
  `recommended` (the default) is a standard shell: every surface it draws
  reads contract tokens, so any theme restyles all of it. `paired` is an
  art-directed shell: its own bars and desktop take surfaces *and* the ink on
  them from module tokens, so they keep their design under any theme, while
  the user's theme styles Settings, menus, popups and other shared surfaces.
  **Shipped:** the declaration, `extends` inheritance, the theme state's
  `binding`, which Settings › Appearance uses to say which applies, and the
  pin: a profile that `mesh install` or `mesh profile create` starts from a
  `paired` composition pins its theme, unless the profile already pins one.
  Moving that profile to another composition removes the pin again; a theme the
  user picked stays, and updating the composition never adds one back.
- `slots.<point>.replace` gives the replaced module's position to the target
  module's own contribution at that point — its id, entry and props — and folds
  in the target's separate entry so it renders once. A target that contributes
  nothing there is the diagnostic `slot_replacement_missing`, and the position
  is dropped.
- `extends` forks a family: the base composition's decisions plus the deltas you
  disagree with. Cycles are rejected.
- `mesh.uses.sources` says where to fetch a dependency that is not installed. A
  registry later fills the same map from an index.

#### Machine host presets

**Shipped since runtime revision 6.** The root graph can select one installed
composition as a machine host. A host may extend another host. Every member
of that chain can supply only `mesh.compose.providers` (canonical interface
name to backend module ID) and `mesh.compose.backgroundServices` (backend
IDs). The provider map inherits by interface and background services form a
union. Roots, settings, resources, dependencies, capabilities, slots,
subtraction lists and further host selection are forbidden. Missing hosts,
cycles, a non-composition host, or a surviving default that names a missing
backend or the wrong interface fail resolution with the offending ID.

A shell may set `mesh.compose.defaultHost` as a fallback for older roots.
The closest declaration in the shell's `extends` chain wins. An explicit
root `mesh.host` replaces this fallback entirely. The unused fallback need
not be installed. Without either selection there is no machine layer.
Installing a service-only preset makes it available and leaves the current
shell selected. A derived preset must also inherit only service defaults.
`profile create` points users of such a preset to the root `mesh.host`
field. A host grants no capabilities to a backend.

A shell composition **declaring** `defaultHost` can request optional startup
through its own `mesh.uses.optionalInterfaces`. Exactly one compatible
installed provider can start if neither a binding nor a subtraction already
decides the request. Missing, incompatible or ambiguous candidates leave
that optional service unselected. The provider's usual permission checks
still apply. An optional read by a UI module, or an optional declaration
on a composition without its own `defaultHost`, remains passive. Selecting
a root host alone does not turn these reads into startup requests.

### 5.3 Shell profiles and live switching

**Status: shipped** for profile documents, scoped preferences, multiple root
instances, activation closure, transactional live switching, and composition
instantiation. Built-in management interfaces are described in §5.4; broader
tooling and API coverage follows each detailed specification.

A profile is an **instance of a composition plus the user's deltas**:

```json
{
  "schemaVersion": 3,
  "from": { "module": "@alice/desk", "version": "2.1.0" },
  "roots":    { "@mesh/navigation-bar#top": { "active": false } },
  "settings": { "shell": { "i18n": { "locale": "sk-SK" } } }
}
```

A profile without `from` supplies its own shell decisions over any host
selected by the root. Otherwise layering runs machine host → base composition
→ derived composition → profile. The most specific value wins per field,
with two deliberate exceptions.

- **Ordered resource chains replace rather than merge.** An icon or font chain
  is an ordered fallback list; interleaving two orderings has no meaning. An
  omitted chain inherits; an explicit empty chain (`"icons": []`) selects no
  packs.
- **A user may deactivate an inherited root but not delete it.** Deletion is not
  expressible in a delta layer, and an update would resurrect it anyway.

Both composition layers and profiles accept `removeBackgroundServices`
(module ids) and `removeProviders` (canonical interface names). Each layer
subtracts those inherited entries before applying its own additions. A more
specific explicit service or provider choice may restore an entry. Removing a
provider binding clears that selection; ordinary dependency and sole-provider
inference still apply. A service ID removed by a shell or profile also
suppresses a machine default that would start that backend as a provider.
An explicit shell or profile binding can still select it. These removals
never disable a required dependency.

Profiles also persist `slots` overrides, so detaching a composition preserves
extension-point replacement, suppression, and ordering. Forced uninstall of a
composition, including an `extends` ancestor, resolves every affected profile
before removal and stores its complete effective composition without `from`.
Roots, settings, resources, and both kinds of slot overrides survive; orphaned
root overrides remain stored as inactive roots. Profile revisions advance
through the normal transaction. Forced removal of an
inherited service uses subtraction deltas while retaining composition provenance.

A user override keyed to a root the composition no longer declares is
**retained and reported** (`orphaned_profile_override`), never dropped —
discarding it would lose the user's work on every upstream rename. A root the
profile explicitly activates for an installed UI module (what `mesh-shell
profile add` writes) is the user's own addition, not an orphan.
`mesh profile prune` clears them on request, including the `nodeSlots` maps
keyed by a removed or orphaned root.

Sparse composition and profile placement contributes only the fields the author sets. A window’s manifest `appId` projects to the effective instance setting `surface.app_id`.

Profiles are stored as `profiles/<id>.json`; `active-profile` contains the
selected id. Their positive root list is not an installed-module allow-list:
only user-composed roots and explicit choices are stored, while declared module
dependencies, resource dependencies, interface modules, and a sole compatible
provider are inferred. The installed directory remains the complete available
catalog.

```json
{
  "schemaVersion": 1,
  "roots": {
    "@alice/weather#default": {
      "module": "@alice/weather",
      "entrypoint": "main",
      "active": true
    }
  },
  "backgroundServices": [],
  "providers": {},
  "resources": { "icons": [], "fonts": [], "languages": [] },
  "settings": {
    "shell": { "i18n": { "locale": "en-US" } },
    "@alice/weather#default": { "props": { "global": { "units": "metric" } } }
  }
}
```

Presence composes an instance; `active: false` temporarily removes it while
preserving identity and overrides. Every root field is sparse in an overlay: an
overlay that omits `active` (for example, one that only moves the surface)
inherits the less-specific decision, and a root no layer decides about is
active. `surface` on an instance is sparse: omitted
fields inherit `mesh.surface`, and only user changes are written. Installing a
frontend directly creates or re-enables its `#default` instance. Component,
interface, and library modules are availability/dependency nodes rather than
independently enabled units.

Schema 3 adds sparse nodeSlots, keyed by root instance and then by the
component-local slot name. Each record holds an ordered nodes list; every node
has a stable id, a use reference in source-module-id:contribution-id form, and
literal public prop overrides.

Each list replaces the less-specific list wholesale. An explicit empty list
empties the slot, while an absent key inherits composition or author defaults.
Placement ids preserve component VM and storage identity across reorder. The
contribution must satisfy the slot contract, and props validate against its
exposed props. Selected modules join the activation closure and gain no
capabilities from their placement.

A profile is a declarative starting point for one shell composition. It lists
root component instances and their surface placement, explicit provider choices
where several compatible providers exist, resource selections, root background
services, and profile-scoped overrides. It is not a systemd-like unit graph:
there are no process users, privilege levels, restart policies, or general
ordering language.

Required services are inferred from component interface dependencies. A sole
compatible provider may be selected automatically; ambiguity requires an
explicit profile binding. Components with missing optional services degrade
locally. A required service never rejects the whole candidate; it affects only
its consumers:

- **No provider installed:** the consumer activates and sees the interface's
  health as `unavailable` until a provider is installed or enabled.
- **Providers installed but none can serve it** (incompatible version,
  ambiguous without a binding, or no valid typed contract): the consumer is
  blocked with `interface_dependency_blocked`.

When a profile root is blocked, the graph also drops inferred modules
reachable only through that root. Shared dependencies and independent
profile selections remain active if eligible. [02 §3](02-installation.md)
describes the install-time checks.

Startup and live switching resolve the complete `extends` chain and profile
before mounting frontend roots or computing effective settings. Inherited roots,
surface overrides, settings, resources, and slot placements therefore have the
same meaning in both paths. Resolution preserves the stored profile revision;
it never writes inherited defaults into the sparse profile. Shared-settings
reloads apply the same resolved composition. `resources.theme` remains a
recommendation beneath the user's shared theme choice; profile theme settings
explicitly pin a theme.

Each activation resolves grants using the capability catalog and root
`capabilityApprovals` from the same graph snapshot. An approval change
changes the graph revision. If a candidate active root cannot obtain its
required grants, the switch fails before commit and the current desktop
remains available.

Live profile switching is transactional: validate the candidate, diff it
against the active graph, retain identical service instances, initialize new
services and hidden surfaces, reveal the new roots, then remove orphaned
objects. Failure before commit leaves the active profile untouched. A
switch starts its new service providers once its candidate is read, alongside
resource and surface preparation. It commits once every candidate provider
is ready, or 250 ms after they started if some are still starting. A provider
adopted while starting serves its interface's contract defaults until its first
snapshot; if it then fails, it enters the ordinary bounded recovery of an
active provider. A provider that fails or emits an invalid snapshot before
commit aborts the switch, and cancelling a switch stops the providers it
started. Changes to
the authored graph or active profile observed during preparation are reconciled
after the candidate commits or aborts. Cooperating profile pointer writers use
a control-plane lock to reject a pointer changed during preparation.

The shell keeps running the current desktop while a worker reads the
candidate and while another saves the pointer, the last step before the
commit. Settings writes requested during that save wait for it. If the switch
aborts during the save, the previous pointer is restored. A shared settings
write that lands while a candidate is being prepared stays in effect after
the switch.

When a provider replaces another generation of the same module, its
`start(self)` sees the active provider’s in-memory `self.storage`, including
writes waiting for the normal flush interval. Startup edits stay private to
the candidate. Once it publishes an initial snapshot it waits for commit.
A discarded replacement cannot persist its edits. After commit the incoming
provider waits for its predecessor’s stop hook and final flush before taking
over the document. Disjoint edits and deletions survive. If both wrote the
same top-level key differently, the active provider’s later edit wins and
the runtime reports the conflict. The usual size limit and on-disk revision
check still apply.

The previous desktop stays mapped until each visible incoming surface
and its output copies have submitted a frame. A hidden prewarm or a buffer
waiting for a Wayland configure cannot trigger retirement. The 800 ms
fallback starts when synchronous activation work has finished. Reduced
motion retires the outgoing surfaces at that boundary without an exit fade.

Switch requests coalesce, latest first. A request that arrives while an
earlier candidate is still being read or its resources prepared cancels that
preparation. One that
arrives while a candidate's services are starting, a provider switch (including
startup's) is being prepared, or a durable control-plane write is pending waits
and starts once that work commits or aborts. A later request replaces a waiting
one. A replaced request is answered `superseded` (`"status": "superseded"`, with
`superseded_by`), and only the final request receives the real outcome. A
relative "next profile" request counts from the waiting target.

`mesh-shell profile use <id>` requests that transaction from a running shell
over its private IPC socket; when no shell is running it updates the pointer for
the next start. `profile set` and `profile unset` edit sparse profile settings.

### 5.4 Core-provided interfaces

**Status: shipped.**

The shell is the provider for these interfaces. They are declared, resolved, and
capability-checked exactly like a backend module's, and they are how a module
changes composition or configuration, locks the session, draws a request for
administrator access or reads the shell's diagnostics:

These are core-owned platform mechanisms. Settings, devtools, and package UIs
are ordinary `.mesh` components consuming them; replacing a UI does not replace
the authoritative settings engine or transaction machinery. See
[00 §2](00-philosophy.md#2-core-owns-platform-invariants-modules-own-experiences).

| Interface | Methods | Capability |
| --- | --- | --- |
| mesh.composition | apply_roots, apply_node_slot, apply_node_slots, reset_node_slot | service.composition.control |
| mesh.composition | edit | service.composition.control + service.theme.control + service.settings.control |
| `mesh.packages` | `install`, `uninstall`, `set_module_enabled`, `set_provider`, `switch_profile`, `restart_shell` | `service.packages.control` |
| `mesh.settings` | `set_prop`, `unset_prop`, `set_provider_setting`, `set_layout_preference`, `set_output_preference`, `set_reduced_motion`, `set_auth_agent_enabled` | `service.settings.control` |
| `mesh.theme` | `set_theme`, `set_icon_theme`, `set_sound_theme`, `set_font_family`, `set_font_size`, `set_shell_scale`, `set_backdrop_image` | `service.theme.control` |
| `mesh.locale` | — (state projection; host read/write APIs) | `locale.read` / `locale.write` |
| `mesh.automation` | `approve(id, scope)`, `deny(id)`, `revoke(client)`, `make_read_only(client)` | `service.automation.consent` / `service.automation.control` ([11 §2.2](11-automation-ipc.md#22-consent)) |
| `mesh.capture` | `start()`, `stop()` | `service.capture.control` (high) / `service.capture.stop` (elevated) |
| `mesh.session-lock` | `lock`, `authenticate` | `service.session-lock.control` / `service.session-lock.authenticate` |
| `mesh.auth-agent` | `submit`, `respond(text)`, `choose_identity(uid)`, `cancel` | `service.auth-agent.respond` |
| `mesh.diagnostics` | `dismiss`, `reveal` | `service.diagnostics.read` / `service.diagnostics.control` |

Runtime revision 3 exposes `mesh.composition.apply_roots(profile_id, roots, expected_generation)`.
A batch of 1–128 distinct edits uses `{instance, active, anchor?}`. The
instance ID names the installed UI module and a stable suffix. A true
`active` mounts or reactivates the instance. An optional layer edge
(`top`, `bottom`, `left`, `right`) changes its placement. A false value
deactivates an inherited root or removes a profile-added root and its slot
placements. Activation uses existing grants. The service validates the
batch and generation before writing the profile. A running profile goes
through normal live activation. Use `mesh.settings.set_prop` for exposed
instance preferences and `apply_node_slots` for ordered children.

```luau
local composition = require("mesh.composition")
function add_panel()
    return composition.apply_roots(composition.profile_id, {
        { instance = "@example/panel#secondary", active = true, anchor = "bottom" },
    }, composition.generation)
end
```

Runtime revision 4 adds `mesh.composition.edit(profile_id, action, expected_generation, edits?)`.
The active profile accepts `preview` and `apply` with 1–128 edits. Each
successful preview becomes the base for the next preview. Pass the current
published generation on every call. Wait for the tracked call to complete
before sending the next one. Check `previewing`, `can_undo` and `can_redo`.
The methods require all three grants in the table because a single action
can replay an entire profile edit, including settings and style changes.

| Operation | Fields and effect |
| --- | --- |
| `root` | `instance, active, anchor?` as in `apply_roots` |
| `duplicate` | Copy an active `source` to an unused `instance` in the same module, including slot placements and instance prop overrides |
| `replace` | Deactivate `source` and activate a new `instance`. The placement edge carries over. Slot and prop overrides only transfer within a module. |
| `slot` | `root_instance, slot, nodes?` for an author-declared slot. Omit nodes to reset it. |
| `prop` | `instance, name, value?` for an exposed prop on the final active root. Omit value to clear the override. |
| `stylesheet` | `css` with scoped public part rules. `append = true` extends the effective stylesheet. The default replaces the profile stylesheet. |

Each edit uses the operation name in `op`. Roots are resolved before slot
and prop validation. A preview mounts the candidate without saving it.
`confirm` persists the current preview, and `cancel` returns to the saved
profile. `apply` commits any preview together with the supplied changes.
The shell journals persistent changes until activation succeeds. Background
writes recheck the profile revision under the transaction lock. Validation
or activation failures retain the previous layout. A conflicting external
write prevents confirmation. Cancel reloads the latest saved profile.
During a preview, separate control-plane settings and placement writes
are refused. A normal profile activation ends preview and history.

`undo` and `redo` operate on up to 24 committed snapshots in this shell
session. Confirm, cancel, undo and redo take no edit list. The history
belongs to the current saved generation. Saving a new edit clears redo.

At startup and after a profile switch commits, `mesh.packages.profiles` lists
the installed profile IDs and `mesh.packages.active_profile` identifies the
running profile. Version 1.2 adds `profile_details`, an object keyed by profile
ID. Each entry contains the source composition ID (`composition`), selected
theme ID (`theme`) and catalog label (`theme_label`). Fields can be null.
Version 1.4 adds `roots` to each resolved profile. Active roots
report `instance`, `module`, `active`, `role`, `designed_anchor` and the
placed `anchor`. Use the latter to draw a preview in script. Placement
can be null for surfaces without an edge. The active preset reports the running theme. Other presets prefer a saved
theme over the shared selection and then the composition recommendation.
An unreadable profile stays listed without details. Desktop preset pickers
use these fields to label layouts and themes, keeping IDs stable for switching. A newly mounted frontend can read the latest
state of its declared services even if its first read occurs on a page opened
after activation and the provider has published no changes.

A successful switch may remove the component that requested it. Once a
service call is applied, the shell retires its reply if there is no remaining
recipient. This does not create an active problem. Failed replies that cannot
reach the caller remain visible in Diagnostics.

A refused `set_module_enabled` or `set_provider` call is answered as failed with
the reason. `install` and `uninstall` are refused while a profile switch,
provider switch or settings write is still being applied; the caller can try
again when it has finished.

`mesh.packages` 1.1 also describes each installed module in `modules`: `id`,
`kind`, `enabled`, `root_layout` and `path`; `uses` (modules, required and
optional interfaces, the active `interface=provider` bindings, resource packs,
keybind actions, native binaries with availability, required and optional
capabilities); `provides` (interfaces and themes with localized labels,
settings namespaces, the localized generated prop schema, live root instances
and any settings page); and graph `diagnostics` and `health`. The shell
rebuilds it when the graph, profile, packages, locale or theme change,
independent of the debug overlay. Prop values are not repeated there: they are read from
`mesh.settings.namespaces`, which republishes on every write.

`mesh.packages` 1.3 adds `runtime` and `restart_shell`
([§3.5](#35-runtime-compatibility-meshminruntime)). `runtime` holds this
process's `revision`, the `installed_revision` of the binary on disk (null
when it reports none), and `modules`: one `{module_id, module_name,
required_revision, hold, remedy}` per module that needs a newer runtime, with
`hold` `held` or `excluded` and `remedy` `restart` or `update`. Its top-level
`remedy` is `restart` when restarting would load at least one of them,
otherwise `update`, and null when nothing waits. `restart_shell()` shuts the
shell down and starts the binary on disk in its place; core never calls it on
its own.

`mesh.packages` 1.5 adds asynchronous registry search, package details,
staged install previews, approval binding and operation progress. See
[02 §6.3](02-installation.md#63-installing-by-module-id) for the ticket,
cancellation and review contracts.

The fifth core interface, mesh.composition, publishes the active profile
generation, roots, named slots, effective/default placements, and compatible
contribution palette. Its apply_node_slot, apply_node_slots and reset_node_slot
methods require service.composition.control. Writes replace or reset complete
ordered lists and include the observed generation; stale writes fail with
node_edit_generation_conflict. apply_node_slots replaces several
`{root_instance, slot, nodes}` lists in one profile write, so moving a node
between slots either commits both lists or neither. It exposes no profile paths or editor-specific
canvas model, so a visual editor remains an ordinary `ui` module.

The capability is the whole gate. **No module id is consulted**, so a
third-party settings frontend that declares `service.packages.control` has the
same reach as `@mesh/settings`, and `@mesh/settings` without the capability has
none. This is what makes the settings experience replaceable rather than merely
mountable.

`mesh.diagnostics` publishes the shell's active issues, recorded and
resolved by core: up to 50 rows, errors first and newest first, each with
`id`, `module_id`, readable `module_name`, `instance_id`, `severity`,
`category`, an English `title`, a one-line `summary`, the full `detail`,
`source_path` and `first_seen` (Unix seconds), plus `error_count`,
`warning_count`, `total` and `revision`. Frontend source and compile
diagnostics are included. The state is republished only when that projection
changes: an issue recorded again each frame changes its count, not its row.
Version 1.1 adds the module health records of
[02 §5](02-installation.md#5-health): `modules` and `interfaces` list the
records that are not `healthy`, `unhealthy_count` counts such modules, and the
`ModuleHealth` and `InterfaceHealth` events carry each change.
`dismiss(id)` hides one active issue from consumers until it resolves, so a
recurrence shows again. `reveal(id)` publishes `reveal_request`
(`{id, serial, time}`), which a diagnostics UI answers by showing that issue;
a toast's "Details" action uses it. Neither method resolves an issue.
A module that needs a newer runtime appears as an issue with category
`compatibility`, severity `warning` while its earlier version keeps running
and `error` when it is not loaded, and a `remedy` of `restart` or `update`;
`remedy` is null on every other issue.

The [locale setters](07-i18n.md) enforce `locale.write` before publishing
the shell request. The read-only `mesh.locale` service carries the committed
locale, fallback chain, direction, hour cycle, first weekday, selection
revision, policy and durable control-plane revision.

A command whose payload does not match the declared arguments is reported as
unsupported and applied nowhere — core-provided methods never substitute a
default for a malformed argument.

#### Window capture

**Shipped.** The `mesh.capture` 1.0 service
allows one visible frontend root to ask the [ScreenCast portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html)
for a single window. The caller needs an explicit high grant and a primary
press, key press or touch on its surface within the last second. Starting
consumes that activation. Automation, IPC and backend calls cannot start a
preview. Invoking a module action over IPC clears the target's previous
gesture even if the action declines keyboard focus. A second request while
one is pending or streaming is refused.
The portal owns selection. There is no window ID argument, monitor fallback
or persistent consent.

`service.capture.read` lets a privacy indicator observe `active` (including
selection), `owner` (requesting module ID), `phase` (`idle`, `selecting`,
`streaming` or `failed`), optional `error` and optional `frame`. The start
result acknowledges the request only. For example, an unavailable portal
can subsequently report `portal_unavailable`, a monitor-only portal
`windows_unavailable`, and a cancelled picker `cancelled`. The frame handle
resolves only while painting the requesting root's own primary target.
Another instance, a promoted popup, or an inspector cannot use the handle
to render those pixels. The pixels never enter script state.

Any shell UI granted `service.capture.stop` can stop the pending or active
session. Closing the portal session, hiding or replacing the root, source
reload, quarantine, session locking and loss of the control grant also
retire the preview. The shell clears its recorded canvas, appearance fade
and uncommitted scene before repainting. Pixels the compositor already
displayed are replaced on the next present.

PipeWire connects only through the portal remote. The worker keeps one
pending image. With GPU presentation it first offers premultiplied RGBA
(DRM ABGR8888) DMA-BUF up to 1440 pixels per axis with an EGL-supported
modifier. The scene worker copies the leased buffer into a private GPU
image. Skia records that image in normal draw order, including clipping
and compositing. Reuse waits on an implicit read fence or, with PipeWire
1.6 headers and driver support, an explicit DRM timeline release point.
If fence export fails the worker completes the copy before release.
Pending acquires skip a frame. Unsupported imports request shared memory.
Loss of the presenting GPU worker retires an active GPU preview.

Shared memory accepts packed RGB, BGR, BGRx, RGBx, BGRA and RGBA up to
8192 pixels per axis. The worker subsamples large windows to at most 1440
pixels on the longer side before publishing RGBA. A source must support
at least one of the offered format and memory combinations.

#### Session lock

**Status: shipped.** `mesh.session-lock` is the core session-lock authority.
Its state is `available`, `unavailable_reason`, `phase` (`unlocked`,
`locking`, `locked`, `authenticating`), `failures`, `retry_after_ms`,
`last_error` (`wrong_password`, `backoff`, `authentication_error`,
`compositor_ended`, `unavailable`), `caps_lock`, `keyboard_layout` (the active
layout's XKB name, such as `English (US)`, or empty when unknown), `fallback`
and `user` (`name`, `real_name`, `avatar` path or null). Reading it needs
`service.session-lock.read` (standard); `lock` needs
`service.session-lock.control` (elevated); `authenticate` needs
`service.session-lock.authenticate` (elevated). `authenticate` takes no
argument: it submits the password the core holds. There is no unlock method.

The authority keeps these invariants:

- It locks through `ext-session-lock-v1` and covers every output, including
  outputs plugged in while locked. The root component whose manifest declares
  `role: "lock"` is mapped as the lock surface on the primary output ([08 §1.3](08-settings.md#13-outputs)); every other
  output shows a core fallback surface. Typing on a fallback surface counts as
  typing in the lock UI.
- It refuses to lock when it could not unlock: without the protocol, without
  `libpam`, without a PAM service file (`/etc/pam.d/mesh-lock`, else
  `/etc/pam.d/login`), or while the password database has no name for the
  session's user, which each lock request looks up again. The refusal is logged and recorded as the
  `session_lock_unavailable` diagnostic.
- Only a successful PAM authentication unlocks. A wrong password, a PAM error,
  an authenticator that has not answered after 30 s, a crashed worker, a crashed
  or missing lock UI, a shell shutdown and a closed Wayland connection all leave
  the session locked. Dropping the held lock without `unlock_and_destroy` is a
  protocol error, so a dying shell leaves the compositor's lock in place.
- After three free failures each further failure waits 1, 2, 4 … s, up to 30 s.
  A password sent while `retry_after_ms` is non-zero never reaches PAM.
- When the lock UI is quarantined, reports a runtime failure, or is absent, it
  is unmapped for the rest of that lock and the core fallback takes input on
  every output. The fallback depends on no script, font or layout code: a dark
  backdrop and a field whose frame shows idle, checking or failed and whose dots
  count typed characters. Enter submits, Backspace deletes and Escape clears.
- While the lock is held, keyboard input reaches only the lock UI or the
  fallback, whichever surface the shell focused before locking.
- Passwords are never logged, persisted, published in state or recorded in the
  method-call journal, and never enter a script: see
  [protected password input](#protected-password-input).

`mesh-shell lock` and the `shell:lock` IPC command request the lock
([11](11-automation-ipc.md)). The shipped lock UI is `@mesh/lock-screen`; the
`@mesh/desk` composition includes it. A profile without a `lock` root still
locks and unlocks through the core fallback.

#### Protected password input

**Status: shipped.** On a `lock` or `auth-prompt` surface the shell takes typed
text before the component sees it and keeps it in one buffer that is wiped on
submit, on Escape, when the request or lock ends, and on drop.

- The component's `<password>` field receives one `•` per typed character
  through its ordinary `value` and `oninput`. No script, retained tree,
  snapshot or input method holds the text.
- With a password field focused, Enter submits, Backspace deletes the last
  character, Ctrl+Backspace and Escape clear the field, and Space types. The
  cursor stays at the end. A submit button calls `authenticate()` or `submit()`.
- `onkeydown` and `onkeyup` report only keys whose name says nothing about the
  text: Tab, Enter, Space (outside a password field), the arrows, Home, End,
  Page Up and Down, modifiers and F1 to F12. Text typed while a button has focus
  goes into the password.
- A focused plain text field works as on any other surface. An answer typed
  there reaches the script and is not protected.
- At most 510 bytes are kept, which is what PAM reads.

#### Authentication agent

**Status: shipped.** `mesh.auth-agent` is the core's polkit authentication
agent. Programs ask polkit for administrator access, `polkitd` calls the shell
over the system bus, and the root whose manifest declares `role: "auth-prompt"`
draws the request. How to make MESH a session's agent is in the
[guide](../guides/authentication-agent.md).

| State | Meaning |
| --- | --- |
| `available`, `status`, `reason` | Whether the shell answers this session's requests: `registered`, `registering`, `other_agent`, `disabled`, `no_prompt`, `no_helper`, `no_polkit` or `no_session`, with polkit's own words in `reason` where it gave any |
| `active` | A request is on screen |
| `request` | `id`, `action_id`, `message`, `icon`, `program` (`name`, `path`, `pid`), `details`, `identities` (`uid`, `name`, `real_name`) and the chosen `identity` (a uid) |
| `phase` | `idle`, `starting`, `prompt` or `checking` |
| `ready` | The grace period is over and input counts |
| `prompt`, `echo` | What PAM asks, and whether the answer may be shown |
| `info`, `error`, `error_message` | PAM's message; `wrong_password` or `message`; PAM's error text |
| `failures`, `attempts_left`, `retry_after_ms` | Retry state |
| `queued` | Requests waiting behind this one |
| `caps_lock`, `keyboard_layout` | As in `mesh.session-lock` |

`submit` sends the held password, `respond` answers a prompt whose `echo` is
true, `choose_identity` starts over as another offered user and `cancel`
dismisses the request. A refused call returns `ok = false` and `status`:
`not_the_dialog`, `no_request`, `not_ready`, `no_user_input`, `backoff`,
`empty`, `too_long`, `not_asked` or `unknown_identity`. Reading the state needs
`service.auth-agent.read`, calling a method `service.auth-agent.respond`; both
are elevated.

The core keeps these rules, whatever the module does:

- **Who may ask.** Only the current owner of `org.freedesktop.PolicyKit1` on
  the system bus. Any other caller gets `NotAuthorized`.
- **Who may answer.** Only the module that owns the dialog, and only within two
  seconds of a key or button press on it. Show, hide, popover and role requests,
  aliases, declared IPC actions and accessibility actions other than focus are
  refused for the surface, so no script or client can raise an empty dialog or
  approve a request. Assistive technology users answer with the keyboard.
- **Who is asking.** Message, action id and details come from polkit. The
  program's name and path come from the kernel's record of the process polkit
  names; a path is absent for a process of another user. Control and
  direction characters are removed from every text.
- **Accidental input.** Keys and presses in the first 500 ms are dropped, and
  each one extends that by 250 ms, up to 1.5 s in all. A held Enter or Space does not count.
  Meanwhile and afterwards the keyboard belongs to the dialog: keys that arrive
  at another surface are dropped.
- **One helper per attempt.** The password goes to polkit's set-user-ID
  `polkit-agent-helper-1` (or its socket) on standard input, as does the
  cookie. The program must be a root-owned set-user-ID file in directories only
  root can write; it is looked up in the known NixOS, Arch, Fedora and Debian
  locations and never through `PATH`.
- **No request hangs.** It ends when the user cancels, polkit withdraws it, the
  session locks, the dialog fails, five passwords were wrong, the helper is
  silent for 60 s, or nobody touches the dialog for five minutes. Up to 16 more
  wait in turn; one beyond that is refused.
- **One agent per session.** The shell registers only with a healthy dialog, a
  usable helper and `shell.auth_agent.enabled`. When another agent is
  registered it stays out, publishes `other_agent` and retries when polkit
  reports a change, and once a minute.

There is no core fallback dialog, unlike the session lock. The fallback has no
text to say who asks, and a password must not be typed into a box that cannot
say. Without a working dialog the shell unregisters, and polkit tells the program
that no agent is available.

The shipped dialog is `@mesh/auth-prompt`, part of every shipped composition.

## 6. Scripting model

**Status: shipped.** Backend and frontend scripts run in a real Luau VM
(`mlua`); hand-written parsing/interpreting is migration debt to remove.

- `local` = private; bare non-local assignments = public reactive members.
- `self.meta` = instance identity/diagnostics; `self.storage` = shell-backed
  persistent JSON-like document scoped to the module/component/provider
  instance (loads before lifecycle code; flushes on unmount/stop; tracked
  reads rerender only affected components). Changed storage is also written
  after the callback that changed it, at most once every five seconds per
  instance, so a killed shell loses no more than that; a component's is written
  off the shell thread. Assigning a value or key that JSON cannot hold raises
  and leaves the stored value unchanged.
- `require`/`import` are the single resolver for builtin `mesh.*` libraries,
  interface proxies, Luau libraries (`@scope/kit/file`), and component
  definitions (`./x.mesh`, `@scope/name`, and `@scope/name/export` for a
  named component export). `@scope/name/x` is a component only when it is
  bound to a name the template uses as a tag; otherwise it loads the library
  file, so a component export takes precedence over a library file of the
  same name. Likewise `@scope/name` bound to a PascalCase name is the module's
  component even when the module also provides a library.
- **Shipped — frontend Luau libraries.** `require("@scope/name/path")` loads
  `path.luau` under a `mesh.provides.libraries` root (`@scope/name` alone, bound
  to a name that is not PascalCase, loads `init.luau`) of a module the requiring module lists in `mesh.uses.modules`.
  Each component context evaluates a library once, in a private environment
  that reads through to the caller's, so library globals never become reactive
  members. Paths cannot leave the root; sources are limited to 1 MiB; a cycle
  is an error. Libraries run with the caller's capabilities and grant none.
  Backend contexts do not resolve libraries yet. `import(spec, ...names)` returns
  named fields as multiple values.
- Ambient `mesh` global keeps genuinely ambient backend powers (`mesh.exec`,
  `mesh.service`, `mesh.config`); discoverable subsystems prefer explicit
  `require`.
- **Shipped:** `mesh.config().__shell` is the ambient shell context every
  backend sees: `theme`, `theme_mode`, `theme_color_scheme`, `theme_contrast`,
  `theme_is_dark` and `locale`. A backend granted `theme.read` also receives
  `theme_tokens`, the active theme's resolved token map keyed by canonical
  dotted names (`color.primary`, `radius.lg`). Theme, mode and token commits
  update running backends in place and run their `on_poll` once. A backend a
  profile switch restarts starts with the switched-to profile's context,
  including its token map.
- Backends expose `start(self)` (setup, poll registration), optional
  `on_poll(self)`, `on_command_<method>()` returning `{ ok = true }` /
  `{ ok = false, error = "…" }`, optional `on_demand(self, active)` for a
  `demand: "consumers"` provider (§5), and fire declared events via
  `self.EventName:fire(payload)`. `mesh.service.has_consumers()` reports
  whether the interface has consumers. A provider reports its own health with
  `mesh.diagnostics.healthy()`, `degraded(reason, details?)` and
  `unavailable(reason, details?)` ([02 §5.2](02-installation.md#52-how-health-is-set)).
- **Shipped — recursive contract types.** Named types may recurse through an
  optional field or an array, allowing finite trees and linked values. Required
  scalar cycles are rejected. Structural validation checks every member, with a
  depth limit of 64 and a traversal budget of 65,536 values per type check;
  runtime JSON boundaries may impose stricter limits.
- **Shipped — backend tasks.** Backends have the frontend `task` library
  (`task.spawn`, `task.delay`, `task.job`, `task.sleep`, `task.cancel`, `task.now`) once `start(self)`
  runs. The frontend's repeating `task.every` is not installed; a backend
  repeats work through `on_poll`. `start`, `on_poll`, `on_demand`, `on_command_<method>`, stream hooks and `stop` run as coroutines, as do
  tasks: inside them `mesh.exec`, `mesh.socket_request` and `mesh.read_file`
  (`fs.read:<pattern>`, absolute regular files up to the output limit) suspend the
  callback while a host worker runs, and other callbacks keep running. The
  provider becomes ready when `start` finishes; a poll that suspended
  finishes before the next poll starts; a suspended command replies when its
  handler returns and is dropped if the caller cancels. Only successful
  callback completion publishes a service snapshot. Failed callbacks discard
  pending publications while retaining private Luau mutations and table identity;
  the next successful callback may publish those mutations. Later stream callbacks
  remain queued while a stream callback is suspended. Stop cancels previous tasks
  and has a two-second teardown deadline. Calls from contexts Luau cannot yield
  from (metamethods, `table.sort` comparators) still block their callback.
  Synchronous `mesh.exec` waits release a multithreaded Tokio runtime's worker
  so independent tasks can progress. Outside Tokio, or on a current-thread
  runtime, they retain the ordinary blocking behavior. Suspended host
  operations run on reused host I/O threads; at most 64 run at once across
  backends, and a thread idle for 30 seconds exits.
- **Shipped — bounded command capture.** `mesh.exec` runs its child on the
  calling thread and reads stdout and stderr in one poll loop with the child's
  exit. Once the direct child exits or is killed for its deadline, cancellation
  or output limit, its pipes are drained for at most 100 ms; a descendant that
  keeps them open loses the rest of its output and holds neither the caller,
  the child budget nor shutdown. Backend shutdown cancels running commands and
  waits at most two seconds for them.
- **Shipped — backend task retirement.** Normal shell turns discard completed
  retired backend task records and restart timers. A retired backend remains
  owned until both service and event bridge finish; running tasks remain
  available to the bounded shutdown join.
- **Shipped — subprocess stream startup ordering.** Subprocess workers begin
  publishing only after process registration and `started` publication. Immediate
  output or exit cannot precede startup or be overwritten by a late running
  status; bounded queue overflow may still discard records.
- **Shipped — native backend events.** Capability-gated D-Bus signals, PipeWire
  Node/Metadata invalidations, route netlink groups, wlr foreign-toplevel events,
  inotify watches and Unix socket streams use the bounded, generation-owned
  stream lifecycle. Sources register asynchronously, report readiness/failure,
  and are cancelled and awaited at shutdown; individual handles can be closed.
  `mesh.service.set_poll_interval(0)` disables periodic polling. A committed
  edit to the provider namespace updates `mesh.config()` in the same generation
  and requests a fresh `on_poll(self)` if present. A suspended poll finishes
  before the refresh runs. Shipped NetworkManager,
  UPower and PipeWire providers prefer native subscriptions and retain monitor
  and safety-poll fallbacks. Domain state reads and controls remain module-owned.
  API filters, record formats, limits and fallback behavior are in
  [Backend host events](../modules/backend-events.md).
- Core-triggered service actions use that same declared method and generic
  dispatcher. For example, the shell asks for the login cue with
  `mesh.sounds.play` rather than sending directly to a known backend handler.
  It does so once, when the sounds provider first becomes ready, and not at all
  if that takes more than 60 seconds.
- **Shipped — service observation.** A backend that lists an interface under
  `mesh.uses` and holds its read capability receives that service's states and
  events through `on_service_event(self, event)`. Observing creates no demand
  and grants no control. See
  [Backend host events](../modules/backend-events.md#observing-other-services).
- Libraries wrap host APIs; host APIs stay generic. Good:
  `@mesh/backend-kit/process` wraps `mesh.exec`. Bad: Rust core adds
  `mesh.audio.get_volume()`.

## 7. Capabilities & security

**Status: partially shipped** (capability model, sandbox policy, typed trust
tiers, lock provenance metadata, root-graph minimum-tier enforcement, and
detached Ed25519 verification against root-graph trust anchors). Registry key
distribution remains target work.

A capability is a named permission for a host API or service operation.
Required capabilities must all be granted or the module does not load;
optional ones may be denied and
the module must degrade. Enforcement is by construction: the Luau environment
only exposes API functions for granted capabilities; there is nothing to call
without the grant.

- **Consumer capabilities** (`service.audio.read`, `service.audio.control`)
  belong to frontends/automation consuming an interface; they are declared in
  the interface contract's `[capabilities]`.
- **Provider capabilities** are the generic host powers an implementation
  needs (`exec.argv:wpctl:["status"]`, `dbus.read:…`, `net.http`). A provider declaring a
  consumer capability for an interface it implements gets
  `provider_declares_consumer_capability` with a removal action.
- Desktop transfers require separate elevated grants, `shell.drag.send` and
  `shell.drag.receive`. The author of the source or drop node needs the
  corresponding grant. A receiver must also own its handler. On Wayland data
  device v3, a pointer drag offers a copy of text or local file URI references.
  Neither grant allows reading the clipboard, opening a file or synthesizing a
  drag. The runtime checks the hit target, owning module, grant and script
  generation again before delivering dropped data. Removing the surface or
  seat, locking the session and showing the authentication prompt cancel
  pending transfers. See [desktop drag and drop](../frontend/elements.md#desktop-drag-and-drop).
- Executable provider access uses `exec.argv:<program>:<json-args>` grants.
  The host resolves `<program>` through `PATH` or an explicit path, stores its
  canonical target, and matches the complete argument vector. A `*` argument
  is an explicit single-argument glob; a JSON `*` permits any argument vector.
  A `*` inside an argument matches only ASCII letters, digits and `._/@:+=-`,
  so it cannot end the string, word or address it sits in. Grants for
  interpreters and program launchers (`sh`, `python*`, `env`, `awk`, …) are
  rejected when a wildcard reaches code: the only accepted form is a shell
  running an exact `-c` script with whole-argument `*` positional values after
  it (`["-c","test -S \"$1\"","sh","*"]`). Basename grants such as `exec.wpctl` are not executable policy. The explicit
  high-risk `exec.command` capability remains the unrestricted override.
- **Shipped — exec input.** `mesh.exec(program, args, { stdin = text })` sends
  up to 64 KiB to the child through a pipe and closes it, so a secret never
  appears in the process list. It needs its own grant,
  `exec.stdin:<program>:<json-args>` (High), which always names the argument
  vector and is refused for shells, interpreters and program launchers, because
  input to those is code. An `exec.argv` grant does not permit input, and an
  `exec.stdin` grant does not permit the same command without it. The host
  wipes its copy, and neither logs nor journals it; the string in the script's
  VM lives until collected. A child that never reads its input is still bound
  by the command deadline. `mesh.service.can_exec(program, args, { stdin =
  true })` asks whether such a call is granted. `mesh.exec_stream` takes no
  input.
- **Shipped — exec deadline.** A `mesh.exec` child is killed after 5 seconds
  and the call returns `success = false`. Since runtime revision 10,
  `{ timeout_ms = n }` (1–120,000) sets another deadline for that call, for
  commands that wait on something outside this machine, such as joining a
  network. It needs no grant and older runtimes ignore it. Outside a coroutine
  the backend blocks for as long.
- **Shipped — scoped D-Bus calls.** `dbus.call:<bus>:<destination>:<interface>`
  permits `mesh.dbus_call` to one interface at one bus name, or at any name with
  `*` (for per-client services such as StatusNotifier items). `<bus>` is
  `system` (High) or `session` (Elevated).
- **Shipped — scoped D-Bus reads and signals.** `dbus.read:<bus>:<destination>:<interface>`
  permits only `Properties.Get`/`GetAll` for that interface and `Introspect` at
  that name; `dbus.subscribe:<bus>:<sender>` permits `mesh.dbus_subscribe`
  for that sender. Both are Standard on the system bus and Elevated on the
  session bus. Dynamic-client reads may use `dbus.read:<bus>:*:<interface>`;
  dynamic signal sources use `dbus.subscribe:<bus>:*:<interface>` and require
  that exact `filter.interface`. Neither form permits another interface or bus;
  an unqualified `dbus.subscribe:<bus>:*` remains invalid.
- **Shipped — Wayland idle inhibition.** Elevated `wayland.inhibit_idle`
  lets a backend check `mesh.wayland_can_inhibit_idle()` and set one
  idempotent request with `mesh.wayland_inhibit_idle(enabled)` from runtime
  revision 5. Both return false without the grant or compositor protocol.
  Since revision 8, a provider may call
  `mesh.wayland_resume_idle_inhibition()` during startup to restore and
  remember its choice within the same Wayland session. It returns the
  requested state. Editing the approval set of an active module triggers
  graph reconciliation. A committed provider activation without the grant
  clears its previous idle request. The saved
  request is scoped to the compositor socket, graph, interface and provider.
  Only active provider generations contribute. The presentation backend
  applies requests to mapped layer and toplevel surfaces, releasing them
  during session lock and reacquiring them after unlock or remapping.
  An output enter refreshes the request after mapping. Where
  `ext_idle_notifier_v1` is available, a normal idle event during an active
  request triggers a bounded recheck, independent of input-only tracking.
  The compositor determines visibility and whether to defer idle actions.
  See [idle inhibition](../modules/backend-events.md#idle-inhibition).
- **Shipped — scoped processes.** Elevated `process.observe:<basename>`
  permits a backend to list matching same-user PIDs through `mesh.processes`
  and watch one for exit through `mesh.watch_process`. Basenames accept ASCII
  letters, digits and `+.-_`, up to 255 bytes, excluding `.` and `..`.
  The grant exposes no arguments, paths or control. See
  [process observation](../modules/backend-events.md#observing-processes).
- **Shipped — scoped files.** `fs.read:<pattern>` and `fs.watch:<pattern>`
  permit `mesh.read_file` and `mesh.watch_path` on matching paths. Patterns
  are absolute or start with `~/` (home); `*` matches within a segment and a
  `**` segment matches any number of segments. Paths match as written after
  dropping empty and `.` segments; `..` never matches, and symlinks inside a
  granted path are followed. Patterns rooted at `/**` or `~/` are Elevated,
  others Standard. There is no unscoped `fs.read` or `fs.watch`.
- **Shipped — plain-language permissions.** Every grant has a short
  description (`describe_capability`): "run `nmcli device wifi rescan`", "read
  battery status", "watch org.freedesktop.UPower for changes". Install
  approval errors include it, and `mesh-shell permissions <module>` (also
  printed after `install`) lists a module's grants by level.
- **Shipped — HTTP.** `net.http` permits backend `mesh.http_request(spec)`:
  bounded HTTP/HTTPS requests with verified TLS, deadlines and redirects. A
  redirect cannot leave HTTPS, carry the caller's headers to another origin, or
  lead from a public address to a local one. The call yields in a coroutine. `cache = true` returns a module-scoped cached
  file for binary data rather than exposing arbitrary filesystem writes. See
  [backend host APIs](../modules/backend-events.md#http-requests).
- **Shipped — owned D-Bus names.** `dbus.own:<bus>:<name>` permits
  `mesh.dbus_serve` to own one well-known name and export one interface at one
  object path, including declared read-only properties; `<bus>` is `system`
  (High) or `session` (Elevated). See
  [backend host events](../modules/backend-events.md#d-bus-services).
- **Shipped — exec locale.** Exec children run in `LC_ALL=C.UTF-8` so a
  provider parses the same tool output on every host. A call can ask for
  another locale with an options table, `mesh.exec(program, args, { locale =
  "sk_SK.UTF-8" })` (also on `mesh.exec_stream`). `"inherit"` keeps the shell's
  own environment. The option requires the elevated `exec.locale` capability,
  sets only `LC_ALL`, and accepts names of letters, digits and `_ . @ -` up to
  64 bytes; no other environment variable is settable.
- **Shipped — helper lifetime.** `mesh.exec` and `mesh.exec_stream` children
  are forked from one process-lifetime thread with `PR_SET_PDEATHSIG`, so the
  kernel kills them when the shell process dies, including on SIGKILL or a
  crash; provider shutdown still stops them first. Only the direct child is
  bound: a descendant it starts itself can outlive the shell. Launched
  applications are deliberately not bound.
- **Shipped — application launch.** `exec.launch-app` exposes
  `mesh.launch_app(desktop_id)`, which finds `<desktop_id>.desktop` under
  `$XDG_DATA_HOME/applications` and `$XDG_DATA_DIRS/*/applications`, expands
  its `Exec` per the Desktop Entry Specification (quoting, escapes, field codes
  for a launch with no files), honours `Path`, and starts it in its own process
  group with no inherited stdio. It returns `{ ok = true }` or
  `{ ok = false, error = … }`; `Terminal=true`, hidden and non-application
  entries are refused. The function does not exist without the grant.
- **Shipped:** the core catalog explicitly enumerates host powers and the
  built-in service permissions; unknown names are rejected.
- **Shipped — interface-declared service permissions.** Host powers remain
  closed, while an interface contract may declare its own consumer permissions
  under `capabilities.permissions`, each with a privilege level:

  ```json
  "capabilities": {
    "read": ["service.weather.read"],
    "methods": { "refresh": ["service.weather.refresh"] },
    "permissions": {
      "service.weather.read": "standard",
      "service.weather.refresh": "elevated"
    }
  }
  ```

  A permission must live under the declaring interface's namespace
  (`service.<name>.` with `mesh.` stripped, so `mesh.weather` owns
  `service.weather.*` and `acme.sensors` owns `service.acme.sensors.*`), may
  not collide with a built-in or another interface's permission, and must be
  `standard`, `elevated`, or `high`. A refused declaration is an
  `invalid_service_permission` diagnostic and is left out. Valid ones join the
  graph's capability catalog: consumers request and are granted them like any
  other capability, install review classifies them at their declared level,
  and the runtime enforces them through the contract's read, event, and method
  policies. They authorize access to that service only and never grant a host
  power, so new service contracts need no Rust changes to authorize their
  operations. Contract compatibility checks report a removed permission or
  changed privilege level as breaking even if the operation still names
  the same permission. A newly declared permission is additive for existing
  consumers.

**Shipped — what one module can see of another.** Contexts share a Luau realm,
each with its own environment. The realm's libraries and metatables are
read-only, and `getfenv`, `setfenv` and `debug.info` are absent. A `bind:this`
reference exposes the child's public members, but interface proxies and tables
of its `mesh` API read as nil through it, so a parent never acts with a child's
grants. `refs` and `elements` in an imported module cover that module's own
nodes ([03](03-components.md)). The method-call journal records names, outcomes
and timing, never arguments or results, and provider event payloads are not
logged. Settings marked secret are not published
([08 §1](08-settings.md#secret-settings)).

Privilege levels (fixed set, part of install UX):

| Level | Meaning | Examples |
| ----- | ------- | -------- |
| `standard` | Safe read access | `theme.read`, `service.audio.read`, `locale.read` |
| `elevated` | Meaningful system interaction or private data; confirm at install | `service.network.control`, `exec.launch-app`, `net.http`, `service.debug.read`, `service.notifications.read`, `service.calendar.read` |
| `high` | Powerful/sensitive; explicit opt-in with warning | `exec.command`, `exec.argv:…`, `exec.stdin:…`, `shell.screenshot`, `dbus.call:system:…`, `service.automation.consent` |

Trust tiers: `core` (shipped, reviewed), `verified` (reviewed + signed),
`community` (unreviewed, user accepts risk), `local` (developer path, no
signature). The tier comes from provenance: an unsigned git source is
`community` and an unsigned path source is `local`, whatever its id. The
`@mesh/` scope is reserved for modules shipped with MESH; installing a git or
path source under it is rejected, so only the unlocked shipped tree is `core`.
A detached `module.sig` contains the key id, algorithm, and
base64 signature over the canonical module id/version/digest payload. Keys are
configured under the root graph's `trustPolicy.keys`; an unknown key, changed
payload, unsupported algorithm, or malformed or unreadable signature blocks
that module before dependency, provider, or frontend contribution activation;
other modules in the graph still load. Threats and
mitigations: capability sandbox (no ambient fs/net/process in Luau),
core-owned grant decisions, execution budgets/isolation for resource abuse,
reserved `@mesh` scope, capability-diff re-approval on update. The root graph may set
`trustPolicy.minimum`; graph construction blocks lower-tier modules before
dependency, provider, or frontend contribution activation. A required
dependency edge never re-enables a trust-rejected module: the module stays
blocked and so does every module that requires it. Lock entries retain
the tier and detached signature metadata, and `verified` entries must carry a
signature that a configured key verifies.

Permission presentation is a separate platform concern. A core-owned decision
does not itself make a dialog unspoofable or impossible to overlay on Wayland.
Any stronger trusted-presentation guarantee remains target design requiring an
identified compositor/host mechanism; ordinary management UI stays in components.

## 8. Module lifecycle

**Status: shipped in outline** (discovery, load, run, error placeholders,
hot-reload of settings/sources); suspension is best-effort.

The Luau runtime charges each callback for CPU time on its executing thread.
Time spent waiting for the OS to schedule the thread is excluded. Blocking
host operations with their own timeouts pause this budget.

```
Discovered → Resolved → Loaded → Initialized → Running ⇄ Suspended → Unloaded
                                      └────────────→ Errored
```

- **Discovered**: manifests read, no code runs; invalid manifests are logged
  and skipped. **Resolved**: dependency graph checked; cycles and
  unsatisfiable deps rejected with diagnostics. **Loaded**: sources parsed,
  nothing executed. **Initialized**: `start()`/component mount with granted
  capabilities and scoped context. **Running**: events, state, paints.
  **Errored**: error logged with context, UI replaced by a bounded placeholder
  (a broken module must not expand or blank its host surface), dependents
  notified; repeated crashing disables the module until re-enabled.
  **Shipped:** the placeholder is a card at most 420px wide: a localized title
  naming the module in readable form ("Glass widgets ran into a problem"),
  the underlying error's first line without runtime wrappers or absolute
  paths, clipped to three lines, and a pointer to Settings → Diagnostics. A
  host that leaves the card less than 76px of height, such as a bar slot, gets
  a one-line variant at most 26px tall: the badge and the title, with the cause
  in its accessible name and its tooltip. Its
  inline styles use theme tokens with fallbacks, so it reads the same under any
  theme, and the shell re-applies its size bounds after every restyle. The full
  message stays in the diagnostic record and the log. A surface or popover
  whose buffer cannot be allocated, because it measures past the 512 MiB cap or
  the buffer budget is spent, fails its component the same way; the other
  surfaces keep running.
- UI modules are compiled at startup; dev hot-reload watches sources and
  settings.
- **Backend recovery:** an active provider that fails, or one started with
  the shell that fails before it is ready while nothing else serves the
  interface, receives up to three supervised restart attempts with
  exponential backoff. Failed replacement initialization consumes an attempt. Readiness starts the healthy-uptime
  window, and a run of at least 60 seconds resets the failure count for the
  next failure. After exhausting the attempts, the shell quarantines the
  provider and tries the next eligible provider with a fresh retry budget.
  Automatic provider readiness preserves quarantine exclusions. An explicit
  provider switch can reset supervision on successful activation, and a failed
  candidate leaves any current provider serving. A provider that is not ready
  30 seconds after launch stops blocking profile switches and graph
  reconciliation: one that started with the shell, is running and only lacks
  its first snapshot is adopted and serves contract defaults, and any other
  fails as a candidate.
- **Shell shutdown:** an accepted shutdown request exits the event-loop turn
  before rendering or idle waiting, then runs component, provider, presentation,
  and worker teardown.
- **Execution boundary:** modules run within the shell process, with private
  environments and explicit public communication. Current same-thread Luau
  contexts share a sandboxed VM. Script errors must be logged and displayed
  locally with bounded failure handling, naming the file as `<module
  id>/<path inside the module>` and its line (Shipped for component scripts,
  template expressions and backend entrypoints); recovery, capability enforcement, and
  resource accounting are distinct obligations. This is not a guarantee against
  native process crashes or process-wide exhaustion.
- **Backend output accounting:** each callback or task resumption includes
  command-result and state-snapshot serialization in its output budget. Its
  transient output charges are released when that execution window ends;
  queued publications retain separate charges until consumed or discarded.
  A standalone snapshot export uses its own execution window.
- **Language direction:** Luau through `mlua` is current. Whether
  TypeScript/JavaScript replaces or supplements it is undecided. WASM and native
  Rust module tiers are not committed targets. Contracts remain declarative
  and language-independent; see [00 §7](00-philosophy.md#7-runtime-and-language-direction).

## 9. Diagnostics are part of the contract

**Status: shipped.**

Every gap must be visible with a concrete author action: missing providers,
missing/optional icons, unresolved resources, undeclared events, capability
misdeclarations, manifest typos, binary availability. Diagnostics name the
module id, field path, and replacement. The debug inspector's Modules tab and
the settings UI render each module's uses/provides graph: required interfaces,
active provider, icons, binaries, capabilities, keybinds, health.

## 10. Authoring workflow (the golden path)

1. `module.json` with everything under `mesh`.
2. UI = `frontend` module consuming interfaces by contract name.
3. Contract = explicit inline declaration or `interface` module (§4); shared
   interface props remain target work.
4. Implementation = `backend` module with `mesh.implements` + generic host
   capabilities + declared binaries.
5. Wiring = profile roots and explicit choices, with dependency closure and
   sole-compatible-provider resolution; the root graph retains the legacy fallback.
6. Configuration = `<props>` / in-script props; users override through the
   settings store and generated UI.
7. Resources = semantic names resolved through packs the user controls.

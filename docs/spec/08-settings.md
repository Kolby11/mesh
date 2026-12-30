# 08 — Settings

> Part of the [MESH Specification](README.md).

Ownership follows [00 §2](00-philosophy.md#2-core-owns-platform-invariants-modules-own-experiences):
the authoritative settings service is built into core. Its UI is ordinary,
replaceable `.mesh` components, as are devtools and package UI.

One logical settings service, sparse and namespaced. **Defaults never live in
stored overrides**
— they come from `<props>` declarations, in-script backend props, interface
props, manifest surface placement, and shell prop declarations. The store
holds *only values the user changed*.

**Shipped — Advanced Settings optimistic edits:** component prop, provider and
module-enabled controls keep a request-scoped display override only while their
service call is pending. Completion clears that request's override, including on
failure, and returns display ownership to authoritative snapshots. An older
completion cannot clear a newer edit. Profile changes discard pending display
state; instance teardown cancels the instance-owned waiting tasks. A failed
request displays a localized update-failed notice.

Settings > Sound edits the sound theme (`shell.sounds.theme`) and the
`@mesh/pipewire-sounds` namespace: volume and which events make a sound. It
previews the cues that `mesh.sounds` 2.0 publishes in `cues`
([13](13-sounds.md)).

Ordered customizable-slot placements are sparse profile composition, not
settings-store preferences. They live in profile nodeSlots records because
they affect the activation closure and runtime component tree. Source defaults
apply when no record exists; a reset deletes the record; an explicit empty
nodes list intentionally empties the slot. Public placement props still reuse
the component's derived props schema and generated control metadata.

"One logical service" describes the user/developer API, not one undifferentiated
ownership bucket. Its effective snapshot joins the installed catalog, active
profile composition, declared defaults, sparse overrides, and runtime status;
the writable source remains authoritative by domain. Package installation owns
availability, profiles own composition, this store owns preference overrides,
and runtime health is observed state. A settings frontend may present all four
on one module page without copying them into `settings.json`.

**Status: shipped** for the store itself (§1–§4), global/per-instance frontend-prop controls
in the generated settings UI (§5), the current shell CLI (§7), and the
`mesh.settings` service contract — reads are a revisioned state broadcast and
writes use the capability-gated `set_prop`, `unset_prop`, and `set_provider_setting` methods
([01 §5.4](01-module-system.md)); **target** for retiring the injected
`settings` prop (components still receive their namespace as a prop rather than
reading the service they declare) and the remaining service-backed CLI
surface. Script-side layer introspection is shipped
([03 §4](03-components.md#4-precedence--one-specificity-ladder)). This replaced the previous multi-file
model (`settings-default.json`,
`shell-settings.json`, per-module `config/settings.json`, six-layer stack) —
those files and their readers are deleted. Schemas no longer come from
`mesh.provides.settings` (deleted); they derive from props
([03 §5](03-components.md)).

## 1. The store

**Shipped.** One JSON document — `config/settings.json` in a repo checkout,
`$MESH_HOME/settings.json` otherwise, `MESH_SETTINGS_PATH` overriding both.
Loaded once into `mesh_core_config::SettingsStore` and shared with every
component; the shell watches the file and re-applies changes live.

**Storage ownership.** Core owns persistence and effective-value resolution.
API consumers use the built-in `mesh.settings` contract instead of depending on
its files; human-editable configuration remains supported. Replaceable settings
UI does not imply a third-party replacement for the settings engine or storage
backend. Core may evolve persistence behind the same contract. Every logical
top-level key is a namespace:

```json
{
  "shell": {
    "theme":  { "active": "@alice/theme", "mode": "dark",
                "tokens": { "color-primary": "#FF6B00" } },
    "locale": { "active": "sk-SK", "chain": ["sk-SK", "sk", "en"] },
    "icons":  { "packs": ["@mesh/user-icons", "@mesh/icons-material"] },
    "fonts":  { "packs": ["@mesh/fonts-default"], "ui_family": "body" },
    "keyboard": { "surface_shortcuts": { "@mesh/navigation-bar": { "mute": { "key": "u" } } } },
    "tooltip":  { "delay_ms": 200 }
  },

  "mesh.audio": { "props": { "global": { "default_output_priority": "headphones" } } },

  "@mesh/pipewire-audio": { "props": { "global": { "poll_interval": 1000 } } },

  "@mesh/navigation-bar": {
    "surface": { "anchor": "bottom" },
    "props": {
      "global":   { "density": "compact" },
      "instances": { "@mesh/navigation-bar#top/import:audio": { "track_width": "28px" } }
    },
    "icons": { "overrides": { "settings": "lucide/settings" } }
  }
}
```

Namespace kinds:

| Namespace | Owner | Contents |
| --------- | ----- | -------- |
| `"shell"` | Core | Theme/mode + token overrides ([04](04-styling.md)), locale ([07](07-i18n.md)), pack chains ([05](05-icons.md), [06](06-fonts.md)), keyboard ([10](10-keyboard.md)), tooltip, and other shell props |
| `mesh.<interface>` | Interface contract | Shared props that survive provider swaps (§4) |
| `@scope/name` | Module | `props` (global + instances), `surface` placement overrides, per-module `icons`/`fonts` chains and overrides |

Rules:

- **Sparse.** A key exists only if the user changed it. `mesh settings unset`
  deletes the key; the declared default wins again. Nothing ever copies
  defaults into the store — a module that changes its own defaults in an
  update still reaches a user who never overrode them.
- **Deep-merged, not replaced.** Setting one field in a namespace leaves its
  siblings on their declared defaults. Arrays (pack chains, activation-key
  lists) replace wholesale: a stored list is a complete ordered replacement by
  intent, not something to append to.
- **Ejectable.** Because the store is sparse, a module the user never
  configured has no block to hand-edit. `mesh-shell config eject <module-id>`
  materializes that module's *effective* surface placement and exposed frontend
  prop values into its namespace, where they become ordinary overrides — pinned
  from then on, like any other stored value. Author-only manifest capabilities,
  such as `mesh.surface.promotable`, are never emitted into that namespace.
  Localized surface values retain their `{ "t": "…", "fallback": "…" }`
  identity instead of pinning only the current fallback, and derived window
  identity such as `app_id` is materialized before it becomes an override.
- **Validated.** Every stored value is validated against the owning props
  declaration / core schema. Invalid values are rejected with a diagnostic
  naming the namespace, the key path, the value found, and what to do; the
  stored value is ignored and the declared default applies. A bad settings file
  is never fatal. A document stamped with a newer `schemaVersion` loads with
  a warning and keeps that stamp when this build rewrites it. This is shipped for the `shell` namespace, `surface` blocks,
  and frontend component props, including unknown-key detection with a "did you
  mean" suggestion. Backend and interface props remain target work with
  [03 §5](03-components.md#5-props-everywhere-non-mesh-modules).
- **Service-written.** Modules read effective values and subscribe to changes;
  they never mutate another module's settings directly. Settings components,
  CLI adapters, and automation clients write through the built-in
  `mesh.settings` service. Core owns validation, precedence, persistence, and
  transaction semantics. Durable module-*internal* data uses `self.storage`,
  a separately scoped module-writable API; a storage write is not a settings
  mutation. Neither path confers access to another module's private state.
- Profile composition owns root instances and ambiguous provider choices
  ([01 §5.2](01-module-system.md)); the settings service holds preference
  *values*, not module-graph topology.

The settings provider exposes effective values with their source layer even
when no raw namespace exists. Writes use typed operations (`set`, `unset`,
`reset`, and atomic transactions with an expected revision); clients subscribe
to structured changes. Profile and package mutations use their own typed
services/capabilities rather than arbitrary JSON paths, although the settings
frontend presents them together.

The shipped `mesh.settings.set_provider_setting(module_id, field, value)`
method writes a scalar or object field declared in a backend’s own settings
schema. Installed, disabled providers can be configured from their manifest
without starting them. It requires `service.settings.control`, validates the field against
that schema, and persists the value in the provider namespace of the active
profile, or shared settings when there is no profile. The field is replaced
whole: an object value drops keys the stored object had and the new one lacks. The committed snapshot
is visible under `mesh.settings.namespaces[module_id]`.

### Secret settings

**Status: shipped.** A settings schema field with `"secret": true` (in
`<props>`: `secret = true`) holds an API key or password:

```json
"api_key": { "type": "string", "secret": true, "description": "Your API key." }
```

It must be a string and may not have a default, which would be public. The
owning module reads the value as usual from its props or `mesh.config()`.
Everything else sees the marker `{ "secret": true }` in its place when a value
is stored, and nothing when it is not: `mesh.settings` state, `mesh.debug`
settings inspection and validation errors. The generated settings UI shows a
masked field that never displays the stored value. The settings file is written
with mode 0600 in a 0700 directory; it is not encrypted, so any program running
as the user can read it.

`mesh.settings.namespaces` publishes only namespaces that have a registered
schema, because without one the host cannot tell which values are secret.

### Portable preferences

**Shipped in runtime revision 7.** [Profile exchange](02-installation.md#sharing-a-profile)
includes only settings explicitly classified for sharing. A module can mark
a top-level field in its own `mesh.provides.settings.schema` as portable.
For example, the notification provider declares the grouping preference
this way.

```json
{ "group_by_app": { "type": "boolean", "default": false, "portable": true } }
```

The field must be in the module's own namespace and pass the installed
schema on both machines. Only modules accepted by the local trust policy
can classify a preference as portable. Reading a declared schema never starts a provider
that the receiving machine has left inactive. Supported fields are booleans, numbers, integers
and enumerated strings made of simple identifiers. Secret fields are always
local. Free text, nested objects, component props, slot props and settings
from unknown namespaces stay local.

The platform includes dock and banner positions, font size and scale,
installed theme pins, light or dark mode and manual or follow-system
policy. Theme overrides are restricted to standard tokens with a numeric,
boolean or hexadecimal color value. Context keys and values must come from
the public vocabulary. Per-root placement includes edge, layer, visibility,
blur, centering, resizability, decorations and generic output choices
(`follow`, `primary`, `every`). Connector names, keyboard and locale choices,
file paths, stylesheets and personal data such as muted applications are
omitted. Import rejects a file that would require filtering again.

### 1.1 Profile scope

**Status: shipped.**

Configuration overrides are profile-scoped by default. Resolution layers a
shared user default beneath the active profile and instance override. Durable
service-owned data such as histories or indexes is shared across profiles unless
the service contract explicitly declares another scope.

A reload of the settings file resolves the active profile again. When that
profile cannot be read (a half-saved hand edit), the reload is rejected and
retried, and the running shell keeps the values it had: an unreadable profile
is never treated as no profile.

`shell.theme.context` holds the user's context keys
([04 §6.1](04-styling.md#context-rules-context)), such as
`{ "density": "compact", "motion": "reduced" }`. It applies over the design
language's own and under the layout's `compose.context`. Like `stylesheet`, it
is not a pin: a profile may carry it without fixing the theme, and releasing a
profile's pin keeps it. An unknown key or value is skipped with a warning.

**The theme is the exception.** `shell.theme` is the user's choice and follows
them across shells. A profile's `resources.theme` (from its composition) is a
recommendation used only while the shared settings select no theme; a
`shell.theme` selection in the profile's own settings is a pin. A
`stylesheet` alone does not pin selection; it is an ordinary profile override
(see [04 §4.4](04-styling.md#44-public-style-parts-and-user-stylesheets)). `mesh.theme.set_theme`
and `set_mode` write where the current value lives: the profile when it pins,
otherwise the shared settings. `set_theme` with `scope: "profile"` pins the
active profile; `scope: "user"` releases the pin and writes the shared choice.
The `mesh.theme` state publishes the effective `scope` (`user` or `profile`).

### 1.2 User layout preferences

**Status: shipped.**

`shell.layout` holds choices about where things sit that belong to the user
rather than to a layout. Every key in the section resolves through the same
three layers, lowest to highest:

1. the layout's own design: its composition's roots and their anchors;
2. the user's default in the shared settings document, applied to every shell;
3. a per-shell override in that profile's `settings.shell.layout`.

Every key has an "as designed" value that hands the decision back to the
layout. In a profile an absent key means "use my default", while the "as
designed" value means "keep this shell as designed whatever my default says".
A composition may not set the section: `compose.settings.shell.layout` is a
manifest error, because a composition states its design with its anchors.

| Key | Values | Default | Rule |
| --- | --- | --- | --- |
| `dock_side` | `left`, `right`, `layout` | `layout` | The side for the root tagged `dock` ([01 §5.2](01-module-system.md#52-composition-modules)) |
| `banner_position` | `layout`, `top-left`, `top-right`, `bottom-left`, `bottom-right` | `layout` | Corner for unpinned `notifications` layer roots |

**`dock_side`.** When the active composition's `dock` root is designed on a
side edge other than the preferred one, every left or right anchor among that
composition's roots is mirrored, including the horizontal part of a corner,
so a notification column designed opposite the
dock stays opposite. Top and bottom anchors are untouched, as are compositions
with no `dock` root and docks on the top or bottom edge. Docks designed on both
sides leave the layout alone and raise the settings diagnostic for
`shell.layout.dock_side`. A root the user placed keeps its anchor: a `surface`
block on the root or an instance `surface.anchor` in the profile, or an instance
anchor in the shared settings where the composition left the root on its
module's default. A hand-built profile (no `from`) is never mirrored; all of its
placements are the user's.

**`banner_position`.** After any mirroring, this preference places floating
`notifications` roots at the chosen corner. It keeps the same pinning rules as
`dock_side`. Choosing `layout` leaves the resolved anchor alone. Notifications
embedded in another component, such as a taskbar balloon, follow their trigger.

Each preference is applied while the effective settings are resolved, so a
change to either layer re-places the affected surfaces live through the same
path as any placement edit: surfaces whose anchor did not change are not
remapped, and exclusive zones follow because they derive from the surface edge.
The surface publishes its placed edge to its content as the `edge` and
`orientation` context keys ([04 §6.1](04-styling.md#context-rules-context)).

`mesh.settings.set_reduced_motion(enabled, scope?)` writes
`shell.motion.reduced` ([09 §5](09-accessibility.md#5-reduced-motion-and-contrast)) the
same way: `global` by default, `null` removes the layer's entry.

`mesh.settings.set_layout_preference(key, value, scope)` writes one key to the
shared document (`scope: "global"`) or the active profile (`scope: "profile"`);
a `null` value removes that layer's entry. The `mesh.settings` state publishes
`layout.<key>` as `{ value, source, global, profile, has_profile }`, where
`source` names the layer that supplied the value (`layout`, `global` or
`profile`) and `global`/`profile` hold what each user layer stores. Each
`mesh.composition` root carries its `role`, placed `anchor` and
`designed_anchor`. Settings uses active roots with role `wallpaper` to
tell whether the current desktop shows the selected wallpaper. Its desktop
preset grid and list draw the placed edges of active `dock` and `panel` roots
from `mesh.packages.profile_details`, including placement overrides and mirrored
layouts. The thumbnails are schematic. They omit unplaced roots and combine
repeated marks of the same role on the same edge. The selector's accessible
description lists those positions in the user's language.

The [composition editor contract](01-module-system.md) groups exposed
instance props, public part CSS, roots and slot placements in a single
preview or saved revision. The editor uses the same prop normalization
and public part parser as the host. A script override retains precedence
over a saved user preference.

#### Notification delivery and privacy

The `@mesh/freedesktop-notifications` settings namespace owns these live
options. The `mesh.notifications` 1.5 state exposes them and `max_popups`.

| Key | Default | Effect |
| --- | --- | --- |
| `group_by_app` | `false` | Keep each app’s entries together, newest app first. Individual actions, dismissal, counts and chronological provider history are preserved. |
| `banner_content` | `show` | `show` displays normal banners. `app` keeps the app name and `hide` shows a generic alert. Both private modes remove sender images, action labels, default actions and message text from previews. |
| `lock_screen_content` | `count` | `hide` removes the notification widget. `count` shows only the count. `show` adds the newest single-line title, capped at 96 characters. Lock widgets never render notification actions or bodies. |

These are presentation preferences. Ambient desktop previews follow
`banner_content` even after a popup expires. The unlocked inbox and modules with
`service.notifications.read` still have access to full messages. A settings
commit refreshes existing previews without replaying `PopupShown`. A malformed
privacy setting on the provider hides preview details.

#### Input activity

`mesh.audio-devices` 1.2 adds three optional booleans. `microphone_active`
and `camera_active` describe observed active connections. An absent value
means unknown. `privacy_indicators` controls visibility on supported bars.
It defaults to `true` in the `@mesh/wpctl-audio-devices` settings namespace.
Changing it does not change application access, recording preferences or
the activity shown in Privacy & Security.

The WirePlumber provider distinguishes active capture links from paused
streams, playback and output monitors. It checks video source identity and
V4L2 or libcamera metadata before reporting camera activity. Direct hardware
access outside PipeWire is outside this signal. The indicator publishes no
application names.

### 1.3 Outputs

**Status: shipped.**

`shell.outputs` decides which outputs the shell's surfaces are shown on. It is
core-owned and resolves like any shell setting: a profile's
`settings.shell.outputs` over the shared document over the default, so each
shell can spread differently while the primary output is usually set once in
the shared document.

| Key | Values | Default | Rule |
| --- | --- | --- | --- |
| `primary` | a connector name (`DP-1`, `eDP-2`) | unset | The primary output. Unset or disconnected: the output containing the desktop origin (0,0), else the first output in compositor order |
| `mode` | `split`, `primary`, `every` | `split` | How the profile's roots are spread ([01 §3.3](01-module-system.md#33-surface-placement-meshsurface)) |

- **`split`**: a layer root that is visible on start goes to the output owning
  its anchor edge of the combined desktop: a top bar to the topmost output, a
  right panel to the rightmost, a bottom dock to the bottommost. When several
  outputs share that edge, the primary wins if it is one of them, else the tied
  output whose centre is nearest the primary's, then compositor order.
- **`primary`**: every persistent root on the primary output.
- **`every`**: every persistent root on every output, each output's copy a
  separate component instance with its own state.

A layer root hidden on start (a launcher, Settings, an overlay) is on-demand and
ignores the mode: it has one instance, on the **active output**, the output of
the surface the pointer or keyboard focus last entered, and on the primary
while none is known or the active output is disconnected. While hidden it
follows the user from output to output; once shown it stays on the output it
opened on until it is hidden. `surface.output: every` still gives such a root
an instance on every output.

In every mode a root on the `background` layer (a wallpaper) is shown on every
output. Windows are placed by the compositor; the lock screen covers the
primary output and core fallbacks cover the others. A root may override its
mode with `surface.output` in its profile placement (`roots.<id>.surface` or
`settings.<id>.surface`): `follow` (the default), `every`, `primary`, or a
connector name. A connector that is not connected follows the mode and raises
the instance diagnostic `surface_output_missing`.

Placement is re-resolved when outputs are connected, disconnected or moved,
when either key or a root's placement changes, and when the active output or a
surface's visibility changes. A layer surface cannot change
output, so a root whose output changes has its compositor surface recreated
while its component, state and retained tree stay; per-output instances are
mounted and retired. A root shown on several outputs keeps its own instance
on the output it already has while that output is still one of them, so a
new primary, a rearrangement or a change of the active output only mounts and
retires the instances of outputs that came or went. The lock screen is the
exception: its own instance follows the primary. Popups and tooltips open on their parent's output. Edge
placement reads the anchor after `shell.layout` (§1.2) has mirrored it.

`mesh.settings.set_output_preference(key, value, scope?)` writes `primary` or
`mode` to the shared document (`scope: "global"`, the default when omitted) or
the active profile (`scope: "profile"`); a `null` value, or an empty
`primary`, removes that layer's entry. Settings › Display writes `primary` to
the shared document, since monitors are hardware rather than layout; Settings ›
Desktop presets writes `mode` at either scope. The
`mesh.settings` state publishes `outputs` as `{ mode, primary, connected }`:
`mode` and `primary` carry `{ value, source, global, profile, has_profile }`
like layout preferences (`source` is `default`, `global` or `profile`, and
`primary.value` is the resolved primary connector), and `connected` lists the
outputs in compositor order as `{ name, x, y, width, height, primary }` in
logical pixels, republished when outputs change.

#### Display confirmation

**Shipped.** `mesh.display` 1.5 providers that publish `supports_preview`
accept `preview_change(change)` and `finish_preview(id, keep)` through
`service.display.control`. A change supplies a `name` and one `kind`.
`profile` names a saved profile. `transform`, `scale` and `mode` name an
output and supply the matching field. `enabled` and `hdr` name an output
and supply `enabled`. Existing immediate commands remain available.

The Hyprland provider snapshots the connected outputs and adaptive sync
before a preview. Its `preview` state supplies an opaque `id`, the change
kind and name, the resolved `primary`, `transform`, expiry in Unix seconds
and `status` (`pending`, `kept`, `reverted`, `expired`, `failed` or empty).
A later preview of the same kind and target supersedes the confirmation
ID and preserves the original return point. Other layout edits wait.
Only the current ID can confirm or revert a pending preview.

Settings shows Keep and Revert above the scrolling Display page. Only
Keep writes the selected profile's resolved primary connector. Without
confirmation, the provider restores the previous configuration after
15 seconds, including while Settings is closed. A same-compositor provider
restart restores an unfinished preview immediately. A new compositor
session starts with the last saved settings. When startup changes a rule,
the provider verifies the restored arrangement once after compositor
plugins load. It keeps stable outputs anchored without resetting a new
preview or applying a saved layout to a changed set of outputs.
Without provider support,
Settings retains the page-owned profile and orientation confirmations.

A named profile uses hardware descriptions for portable matching and
connector names to disambiguate identical hardware. A blank description
only matches the saved connector. If a primary was omitted or can no
longer be identified, applying the profile leaves the current primary
choice alone.

### 1.4 Automation clients

`shell.automation.clients` holds the programs that may use the automation
socket ([11 §2.1](11-automation-ipc.md#21-grants-and-tokens)). Only the shared
document counts, so a profile or composition cannot grant access. The
`mesh.settings` state leaves the section out, and only the automation authority
writes it.

### 1.5 Connection and playback settings

**Shipped.** The providers own these changes. The settings store has no
duplicate copy of a network profile, Bluetooth alias or application route.

- `mesh.network-details` 1.1 exposes `can_configure_ipv4`. `read_ipv4(uuid)`
  returns a saved Wi-Fi or Ethernet profile with an opaque `revision`.
  `set_ipv4` takes the same UUID and revision, the address method (`auto` or
  `manual`), comma-separated IPv4 addresses with prefix lengths, an optional
  gateway expressed as an empty string when absent, comma-separated DNS
  addresses, `ignore_auto_dns` and metering (`unknown`, `yes`, `no`).
  Both calls return `{ ok, profile?, error? }`. The provider checks the saved
  values for changes before writing, rejects unsupported formats, writes
  the settings together, and reads them back. Applying the profile to a live
  link requires a reconnect under the user's control.
- `mesh.bluetooth` 1.1 exposes `can_rename_device`. `set_device_name(id, name)`
  sets the local alias for one paired device on the published adapter.
  The BlueZ provider verifies pairing, adapter identity and the resulting
  alias. The adapter's own name is independent.
- `mesh.device` 1.1 exposes `can_rename`. `set_hostname(name, expected)`
  requests a static computer name through systemd-hostnamed only when
  the current hostname still matches `expected`. The provider accepts one
  lowercase ASCII label of 1–63 letters, digits or internal hyphens and
  excludes `localhost`. Success requires reading back the requested name.
  Settings needs `service.device.rename` and the provider needs its
  optional `SetStaticHostname` command. Both are off by default.
- `mesh.audio-devices` 1.1 exposes `can_route`, and streams may publish
  `playback` and their current `output_id`. `set_output(stream_ids, sink_id)`
  moves playing streams from one application. Sink ID zero asks the session
  manager to follow the system default. The system default stays unchanged.
  The provider reports a partial move or unconfirmed route as an error so
  the UI can leave the available outputs open for recovery.

See [connection and playback permissions](../modules/README.md#connection-and-playback-permissions).

## 2. Where defaults come from

| Value | Default source | User override location |
| ----- | -------------- | ---------------------- |
| Component config | `<props>` defaults in `.mesh` | `<module>.props.global` / `.instances` |
| Backend config | in-script `props {}` in `main.luau` | `<provider-module>.props.global` |
| Interface shared config | `props` in the contract JSON (`module.json`) | `mesh.<interface>.props.global` |
| Surface placement | `mesh.surface` in the manifest | `<module>.surface.*` |
| Per-module icon chain/overrides | `mesh.uses.resources.icons` + `mesh.icons` | `<module>.icons.*` |
| Host/runtime knobs | host prop declarations | `shell.*` |
| Layout preferences | the composition's roots (§1.2) | `shell.layout.*`, shared then per profile |
| Output placement | `split`, primary from the desktop origin (§1.3) | `shell.outputs.*`, shared then per profile; `<module>.surface.output` |
| Authentication agent | `true` (`shell.auth_agent.enabled`, [01 §5.4](01-module-system.md#authentication-agent)) | the shared document; `mesh.settings.set_auth_agent_enabled` writes it, and the state publishes it as `auth_agent.enabled` |
| Keybinds | `mesh.contributes.keybinds` triggers and shell actions | `shell.keyboard.surface_shortcuts` and `shell.keyboard.shell_shortcuts` in the active profile, otherwise shared |
| Automatic keys and hints | Ordered logical characters, both hint modes, top right | Shared `shell.keyboard.key_priority`, `assigned`, `hint_mode` and `hint_corner` |

### 2.1 Blur quality (`shell.render.blur`)

Element `filter: blur()` ([04 §9](04-styling.md)) is the one style whose cost
scales with the area it covers rather than with the number of elements, so it
gets a user-facing dial:

```json
{
  "shell": {
    "render": {
      "blur": { "passes": 1, "max_radius": 96 }
    }
  }
}
```

- `passes` (1–3, default 1) — blur passes per filtered layer. Each pass runs at
  the reduced sigma that keeps the total blur constant, so more passes buy a
  smoother falloff, not a wider one, and cost roughly proportionally
  (measured ~2.8x for two passes). Out-of-range values clamp.
- `max_radius` (default 96) — radii above this are dropped with a painter
  diagnostic instead of rasterized, bounding the worst frame a stylesheet can
  ask for.

## 3. Precedence

The full ladder is defined once, in [03 §4](03-components.md): author default
→ user global → author instance → user per-instance → script → imperative.
The store contributes the two user layers; scripts can inspect them and their
provenance separately from the effective result through `props.source` and
`props.at` ([03 §4](03-components.md#4-precedence--one-specificity-ladder)).
Script/imperative overrides are runtime state and do not persist preferences
implicitly. Per-instance keys are the
composition instance key, prefixed by the root-graph instance id when one
exists (`@mesh/navigation-bar#top/import:audio`).

## 4. Provider-swap survival

Props declared by an interface live under the contract's namespace
(`mesh.audio`), so pinning a different provider preserves them. Props
declared by a provider module live under the module's namespace and are
simply ignored while that provider is inactive — kept, not reset; re-pinning
brings them back.

## 5. Generated settings UI

**Status: partially shipped.** Exposed props from a `ui` module's primary
component produce typed global and per-instance controls, effective values, and
per-row reset actions. Writes are validated and persisted as sparse
active-profile overrides. Surface/resource editing controls remain target work;
contributed settings pages, composition overrides, and module graph inspection
are shipped.

For every module, the settings surface renders, with zero module-specific
code:

- **Props rows** from the module's props declarations: typed controls
  ([03 §3.2](03-components.md)), i18n labels, global scope by default with a
  "this instance only" switch where instances exist, and a per-row reset
  (= unset).
- **Surface placement** controls from the core placement schema.
- **Resource chains** — icon/font pack pickers and per-name override pickers
  writing the §1 shapes; the icon picker writes the user icon-pack module
  ([05 §4.2](05-icons.md)).
- **Module graph info (shipped)** — uses/provides, active provider selection (writes the
  active profile through the appropriate service), capabilities, health, diagnostics
  ([01 §9](01-module-system.md)).

### Which layout renders — one precedence ladder

**Status: shipped.**

```
composition slot override  >  module-provided page  >  generated-from-props fallback
```

- The **generated fallback** stays. Without it a third-party module has zero
  settings UI until someone writes an adapter — worse centralization than a
  hardcoded host.
- A **module-provided page** is an ordinary `mesh.settings.page` contribution
  ([01 §4.3](01-module-system.md)): the module's opinion, not a privilege. Its
  props declarations still govern validation and persistence.
- A **composition** may `replace`, `suppress`, and `order` pages
  ([01 §5.2](01-module-system.md)), so a shell family can restyle or replace
  `@mesh/audio`'s page without touching the audio module.

A module whose page was suppressed reads as having none, so the host falls back
to the generated rows for it rather than showing nothing. There is no
`settings_ui` entrypoint: it was the module-keyed spelling of a contribution
that now has a contract-keyed one.

## 6. Reading settings from modules

Normal prop reads return effective values. This does not hide user intent:
scripts may explicitly inspect the underlying layers through the target
introspection API in [03 §4](03-components.md#4-precedence--one-specificity-ladder).
Scripts decide how to apply preferences within the platform's validation and
permission boundaries.

```luau
-- component/backend config: the props projection
local density = props.density

-- interface shared props (on the proxy)
local audio = require("mesh.audio@>=1.0")
local pri = audio.props.default_output_priority
```

Prop reads are tracked; changes rerender/notify only affected consumers.
Runtime settings reloads (file watch) reapply theme/locale/module changes
hot. *(Proxy `props` access: target; component props tracking: with
[03](03-components.md) Phase 1.)*

## 7. CLI

**Shipped** (`mesh-shell config`):

```
mesh-shell config path                   # the active profile or shared settings path
mesh-shell config show [namespace]       # effective document, or one effective namespace
mesh-shell config doctor                 # report values MESH cannot use, and orphaned
                                         # namespaces; exits non-zero on any error
mesh-shell config eject <module-id>      # materialize effective surface + exposed props (§1)
mesh-shell config reset <namespace>      # drop a namespace's overrides
```

With an active profile, every `config` read and diagnostic includes resolved
composition defaults and profile overrides over shared preferences.
`config doctor` checks backend fields against the provider’s declared settings
schema and checks shared module fields against their platform definitions.
`eject` and `reset` write only the active profile's sparse `settings` map; reset
removes the selected layer's override and reveals inherited values. Without
an active profile, writes use the shared settings document. Writes check the
active pointer, shared revision, and profile revision under core-owned locks.
CLI locale reads and writes use the same resolution and persistence boundary.

**Target** (`mesh settings`, through the settings service):

```
mesh settings get <namespace>[.key]      # effective value + which layer supplied it
mesh settings set <namespace>.<key> <v>  # validate + write the sparse override
mesh settings unset <namespace>.<key>    # delete override; default wins
mesh settings reset <namespace>          # remove all overrides in a namespace
mesh settings doctor                     # as `config doctor`, through the service
```

Orphaned namespaces (module uninstalled) are reported, not auto-deleted —
reinstalling restores the user's configuration.

Embedded component settings are resolved once per effective settings/source
snapshot and canonical source file. Rebuilds reuse the validated projection and
its diagnostics; settings replacement, source reload and catalog adoption clear
the cache. Profile changes invalidate it even when the durable revision is unchanged.


### Shell base text size

`shell.fonts.base_size` is an integer from 10 to 32 logical pixels (default 14)
and scales typography relative to the authored default. `shell.fonts.shell_scale`
is an integer percentage from 70 to 200 (default 100) that scales absolute shell
lengths, including typography. The factors compose; relative dimensions and
animation timing retain their meanings. Geometry reported to component scripts
(pointer positions and deltas, element bounds, scroll metrics) is in the same
scaled CSS pixels, and lengths scripts pass back are interpreted in them. Both
follow shared/profile settings precedence and are changed through `mesh.theme.set_font_size(size)` and
`mesh.theme.set_shell_scale(scale)`, respectively, with `service.theme.control`.
Appearance provides separate controls and resets. Output scale remains a
separate compositor setting.

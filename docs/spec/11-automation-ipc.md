# 11 — Automation IPC

> Part of the [MESH Specification](README.md).

One capability-gated IPC surface lets external processes observe and drive
the shell: scripting tools, test harnesses, and the MCP server for LLMs
([12](12-mcp.md)). It is deliberately **not** a new model — it re-exposes
existing internals: the semantic tree ([09](09-accessibility.md)), element
actions (the `refs.*` action set, [03 §1](03-components.md)), shell-owned
surface channels, and the settings store ([08](08-settings.md)).

**Status: shipped**, except where a section says otherwise.

A separate private control socket (`mesh.sock`, mode `0600`) speaks a raw line
protocol: one `shell:<command>[:<argument>]` per line, answered with `ok`,
`error …` or one JSON line. `mesh-shell ipc <command>` sends one. It has no
handshake, scopes or client names; the filesystem permission is its only
access control. It serves the user's own CLI and compositor binds, and §4.2
describes its commands.

## 1. Transport & protocol

- Unix domain socket at `$XDG_RUNTIME_DIR/mesh/automation.sock`
  (`$MESH_AUTOMATION_SOCKET` overrides it), mode `0600`, in a directory only
  its owner can enter. The shell does not serve from a directory others can
  enter, and drops a peer of another user. Without the socket the shell runs on
  and records the diagnostic `automation_unavailable`.
- JSON-RPC 2.0, one message per line. Batches are refused. `params` is an
  object; an unknown parameter is an error.
- `automation.hello { client, protocol, scopes, token?, ask? }` is mandatory
  first. The protocol is `1.0`; a shell serves every minor of its major, and
  additive changes raise the minor.
- At most 16 clients, 1 MiB per message, one request at a time per connection.
  A client that accepts no bytes for 30 s is disconnected. Each has a queue of
  64 notifications; when it is full, later ones are dropped and their number
  follows as an `automation.event` on the channel `events.dropped`. A client
  that stops reading never delays the shell.
- A request runs on the shell's main thread between input and rendering, and is
  authorized when it runs. An action is answered after the frame it caused, so
  a snapshot that follows shows its result.

An error carries a stable `data.kind` beside the JSON-RPC code and a message
for people:

| `data.kind` | Meaning |
| ----------- | ------- |
| `hello_required`, `unsupported_protocol` | Handshake missing or its protocol unknown |
| `unauthorized` | No grant, or the grant lacks this method's scope |
| `session_locked` | The session is locked (§2.3) |
| `prompt_open` | Something only the user may operate is open (§2.3) |
| `protected_surface` | The target is one of those surfaces |
| `masked_input` | A password field cannot be set |
| `stale_node` | The node is not on screen any more; take a new snapshot |
| `not_visible`, `not_found` | The surface is hidden, or the named thing does not exist |
| `refused` | The shell or the module declined, with the reason in the message |
| `busy` | Four other clients already wait for the user's decision (§2.2); say hello again later |
| `invalid_params`, `method_not_found`, `shutting_down` | As named |

## 2. Scopes — read and act are separate grants

| Scope | Grants |
| ----- | ------ |
| `automation.read` | Tree snapshots, surface and action lists, settings reads, module graph, event subscriptions |
| `automation.act` | Element actions, surface control, module actions, settings writes |

A connection without a grant can call only `automation.hello`. Modules do not
get this IPC: module-side automation is the capability-gated host API.

### 2.1 Grants and tokens

A grant belongs to a client name (1 to 64 letters, digits, `.`, `_`, `-`) and
is stored as `shell.automation.clients.<name>` in the shared settings document:
its scopes, when it was given, and the SHA-256 digest of a token. A profile or
composition cannot supply one, and a malformed entry grants nothing.

The token proves that a connection holds the grant. The shell hands it out once:
in the reply to the waiting connection's next `automation.hello` after approval,
or to the CLI. The client keeps it, readable by its owner only; `mesh-mcp` and
the CLI use `${XDG_STATE_HOME:-~/.local/state}/mesh/automation/<name>.token`. A
connection never gets more than its hello asked for. A hello answered with an
error leaves the token for the next one. Neither tokens nor
digests are logged, published to modules or readable over the socket.

`automation.hello` answers `{ protocol, client, status, granted, requested,
consent, token? }`:

| `status` | Meaning |
| -------- | ------- |
| `granted` | Everything asked for is granted |
| `partial` | Some of it is; a request for the rest may be waiting (`consent.waiting`) |
| `pending` | The user has not answered yet; call `automation.hello` again |
| `denied` | The user declined; the name is not asked about again for ten minutes |
| `locked` | The session is locked, so nobody can be asked |
| `not_granted` | The hello said `ask: false` and there is no grant |

`consent.prompt` says whether this shell has a prompt to answer. An
`automation.grant` notification (`{ status, granted }`) tells a connected
client of an answer or a revocation.

### 2.2 Consent

A hello that asks for more than is granted queues one request per client name,
at most four, for five minutes. The core owns the queue; what the user sees is a
module. `mesh.automation` ([01 §5.4](01-module-system.md#54-core-provided-interfaces))
publishes `clients`, `requests` and `prompt`, whether a mounted module may
answer them. `approve(id, scope)` takes `"read"` or
`"all"` and never exceeds the request. It and `deny(id)` need the `high`
capability `service.automation.consent`. The core also refuses an approval

- from any module but one that holds the capability and has its own surface on
  screen; another holder's prompt being shown does not count,
- before the request was visible for 700 ms, so that a click aimed at what was
  there before grants nothing,
- for any request but the oldest, and
- while the session is locked.

The shipped prompt is `@mesh/automation-consent`, which starts focus on “Don't
allow”. Settings > Privacy & Security lists clients, removes access and reduces
it to reading, with `service.automation.control`. The CLI does the same:

```
mesh-shell automation list [--json]
mesh-shell automation grant <client> [--read-only|--act]   # default: read only
mesh-shell automation revoke <client>
```

`grant` approves the client that waits under that name, or creates a grant ahead
of its first connection. A revocation applies to open connections at once,
before it reaches the disk, and a grant given meanwhile does not return their
access: it has a new token.

### 2.3 What automation never reaches

- **A locked session.** From the lock request until the unlock every method but
  `automation.hello` answers `session_locked`, and no event is sent.
- **Protected surfaces**: the lock surface, the authentication dialog
  (`auth-prompt`), and every surface of a module holding
  `service.automation.consent`, `service.auth-agent.respond` or
  `service.session-lock.authenticate`. Their
  content is left out of trees and queries, and `surfaces.list` marks them
  `protected`. While one is on screen every act method answers `prompt_open`, so
  a client can neither answer a prompt nor cover it. One predicate in the shell
  (`Shell::is_protected_surface`) decides this.
- **Password fields.** A masked input has `masked: true` and no value, cannot be
  searched by value and cannot be set. A field seen masked stays so if its “show
  password” control reveals it. While the user's keyboard is in one, act methods
  answer `prompt_open`.
- **Grants and secrets.** `shell.automation` is not readable or writable,
  `shell.auth_agent` is not writable, and secret settings are withheld (§3.2).
- **Security controls in other surfaces.** After a client acts, every module
  call to `mesh.automation`, `mesh.settings.set_auth_agent_enabled`,
  `mesh.packages.install` and `mesh.packages.restart_shell` is refused
  until the user presses a key, a button or the touch screen. A client can open
  the Settings page that manages grants but cannot operate it.
- **The consent dialog over AT-SPI.** An accessibility action may move focus in it
  but not press its buttons, since any process of the session can send one.

### 2.4 What this does not protect against

Grants bound cooperating clients and keep an agent from doing by mistake what
its user did not allow. They are not a sandbox:

- A client name is a label the client picks, and the process name shown beside
  it is only a hint.
- A process of the same user can read a token file, edit the settings file or
  run `mesh-shell automation grant`. An AI agent with a terminal can therefore
  grant itself access; restrict the agent's terminal to prevent that.
- `automation.act` is close to the user's own power over the desktop: it can
  open a launcher, start programs and change settings.
- Nothing yet guarantees that another program cannot imitate or cover the
  prompt. Trusted presentation needs a separately specified host or compositor
  mechanism ([01 §7](01-module-system.md)).

### 2.5 Attribution

Every act request, refused or not, is logged with client name, method, target
and outcome, and recorded in the debug inspector's method calls with the source
`automation:<client>`. Values are left out: they may be private text.

## 3. Read surface (`automation.read`)

### 3.1 Semantic tree

```
tree.snapshot { surface?, include_geometry?, compact? }
    -> { surfaces: [{ surface, module, children: [node…] }], truncated }
tree.find     { query, include_geometry? } -> { nodes: [node…], truncated }
```

A node is the accessibility node ([09 §1](09-accessibility.md)): `node_ref`,
`role`, and where present `name`, `description`, `value` (with `value_min` and
`value_max`), `states`, `actions`, `shortcut`, `geometry` (last layout box, in
surface coordinates) and `children`. `node_ref` is `<surface>::<retained key>`
and lives as long as the node. A `node_ref` is present only on a node that has a
key. Only surfaces on screen have a tree; their open popovers and promoted
windows are part of it. `compact` leaves out containers without a name, state or
action, and labels that repeat their control's name. A snapshot holds at most
4000 nodes and a search 200; `truncated` reports a cut.

A query is a list of conditions separated by spaces that must all hold:
`role=button name~="volume" surface=@mesh/navigation-bar`. `=` compares exactly,
`~=` finds a part regardless of case. Fields are `role`, `name`, `description`,
`value`, `state` and `surface` (instance or module id).

### 3.2 State reads

```
surfaces.list {} -> { surfaces: [{ id, module, instance, output?, visible, protected,
                                   role, layer, anchor, geometry: { width, height } }] }
settings.get  { namespace, key?, instance? } -> { namespace, key, value, layer }
modules.graph { module? } -> { modules: […] }
action.list   { surface? } -> { actions: [{ surface, action, label, description }] }
```

`settings.get` reads the `shell` namespace with a dotted key
(`theme.mode`) or a setting a module declares, and names the layer that supplies
it: `profile`, `global`, `composition` or `default`. Without `key` it returns
the whole namespace. A setting whose schema has `secret: true`, `writeOnly: true`
or `format: "password"`, or whose name is or ends in a word such as `password`,
`token`, `secret` or `api_key`, answers `secret: true`, whether it is `set`, and
the marker `{ "secret": true }` ([08](08-settings.md#secret-settings)) as its
value; such values inside an object or list are replaced by the marker too.
Settings a module does not declare are not returned.

There is no method that reads a service. Notifications, calendar, tasks and debug
data reach a client only as far as a shown surface displays them.

`modules.graph` lists every module in short, or returns one module's
`mesh.debug` graph record without its setting values.

### 3.3 Events

```
subscribe   { channels: ["tree.changed", "surface.shown", "surface.hidden",
                         "module.health", "settings.changed", "interface.health/*"] }
unsubscribe { channels }
```

Each arrives as the notification `automation.event { channel, data }`.
`tree.changed` names a surface and comes at most every 250 ms for each.
`interface.health/<interface>` follows one interface. Health data is `null` when
the module or interface is healthy again. Changes made while the session was
locked are not reported afterwards.

## 4. Act surface (`automation.act`)

### 4.1 Element actions

The `refs.*` action set, routed through the same shell paths as actions of
scripts and assistive technology:

```
element.click            { node_ref }
element.focus / blur     { node_ref }
element.set_value        { node_ref, value }
element.scroll_into_view { node_ref }
element.scroll_to        { node_ref, top?, left? }
```

`element.click` does what a press does: it runs the element's handler, toggles a
native `switch` or `checkbox`, picks a `radio` or `option`, and opens or closes
the popover a trigger manages.

`element.set_value` is a user's edit of a text field, slider or combobox, so
`oninput` and `onchange` run. A click on a node that is disabled or does nothing
is refused. A `node_ref` that is gone answers `stale_node`; clients take a new
snapshot. There is no coordinate-based synthetic input: semantic targeting keeps
automation robust to theme and layout changes.

### 4.2 Surface control

```
surface.show / hide / toggle { surface }
```

take an instance id, module id or alias, as the CLI does.

The line IPC commands `shell:keys_help`, `shell:keys_hints` and
`shell:keys_hints_toggle` toggle shortcut help, show hints and toggle hints
respectively. `shell:keys_hints:<mode>[:<surface>]` accepts `show`, `hide`
or `toggle`. See [keyboard focus and targeting](10-keyboard.md#5-global-hotkeys).
These commands control presentation only. They cannot invoke a keybind action.

**Target:** the further typed wrappers over the shell's surface requests:

```
surface.promote / demote / toggle_role { surface }
widget.promote / demote { surface, node_key }
widget.set_role { surface, node_key, role }
shell.publish { channel, payload }     # declared shell.* channels only
```

`promote` / `demote` move a **promotable** surface between shell chrome and an
`xdg_toplevel` window without losing its state
([01 §Promotable surfaces](01-module-system.md)); they are refused for a surface
that did not declare itself promotable. These exist on the *external* surface
specifically because MESH keybinds are focused-surface semantic actions and
cannot grab a compositor-global hotkey ([10 §2](10-keyboard.md)) — the user binds
the CLI instead:

```
bind = SUPER, S, exec, mesh-shell ipc shell:toggle_surface_role:@mesh/settings
```

`shell:focus_surface:<id>` (CLI `mesh-shell focus <id>`) moves the keyboard
to a visible surface for the same reason; [10 §3](10-keyboard.md) states its
focus rules. A known target returns `ok` when queued, including a hidden surface
that will ignore focus. An unresolved instance, module or alias returns
`error unknown-surface` followed by the quoted identifier.
**Status: shipped** on the raw line protocol.

The widget forms apply the same non-destructive transition to one retained
widget embedded in a surface. The parent surface and shared component VM stay
alive; only the widget's child target changes between inline layout and an
`xdg_toplevel` window. `node_key` is the stable retained key from the semantic
tree, so automation targets the widget without relying on coordinates.

**Status: shipped** on the raw line protocol for whole surfaces:
`shell:show_surface:<id>`, `shell:hide_surface:<id>`,
`shell:toggle_surface:<id>` (CLI `mesh-shell surface show|hide|toggle <id>`),
`shell:promote_surface:<id>`, `shell:demote_surface:<id>` and
`shell:toggle_surface_role:<id>` (no CLI subcommand of their own). The widget
forms are shipped only as `mesh.shell` calls inside the shell.

`shell:lock` (CLI `mesh-shell lock`) asks the session-lock authority to lock
the session ([01 §5.4](01-module-system.md#session-lock)), so a compositor bind
or an idle daemon can trigger it. There is deliberately no unlock command:
only authentication through the lock screen or the core fallback unlocks.
The line protocol answers once the outcome is known, as one JSON line:
`{"ok":true,"status":"locked"}` after the compositor confirmed the lock (or
when the session was already locked), or
`{"ok":false,"status":"refused","reason":…}` when the lock was refused (no PAM
service, no `ext-session-lock-v1`, the compositor refused or ended it before
confirming). A refusal is also logged and recorded as a diagnostic. The CLI
prints `locked` or exits non-zero with the reason; it gives up after 10 s
without an answer, leaving the request pending in the shell.
**Status: shipped** on the raw line protocol.

```
hl.bind("SUPER + L", hl.dsp.exec_cmd("mesh-shell lock"))
```

`shell:render_path` (CLI `mesh-shell debug render-path [--json]`) reports
whether the shell paints on the GPU, as one JSON line:
`{"ok":true,"path":"gpu"|"cpu","state":"active"|"suspended"|"unavailable","detail":…,"retry_in_ms":…,"faults":…,"last_fault":…,"summary":…}`.
`detail` is the device and format on the GPU path and the fallback reason
otherwise; `faults` counts GPU faults this session including recovered ones;
`retry_in_ms` is set while a suspended path waits to be retried. The CLI
prints `summary` and exits non-zero on the CPU path.
**Status: shipped** on the raw line protocol.

`shell:runtime` answers `{"runtime_revision":N}`, the running process's
runtime revision ([01 §3.5](01-module-system.md#35-runtime-compatibility-meshminruntime));
`mesh-shell doctor --runtime` compares it with the binary on disk.
`shell:restart` shuts the shell down like `shell:shutdown` and then starts the
binary on disk with the original arguments, in the same process id.
**Status: shipped** on the raw line protocol.

`shell.publish` validates the channel against the declared shell-owned list;
interface-domain commands are *not* exposed as raw publishes — drive UI or
use settings, the same rule modules live under
([01 §4.3](01-module-system.md)).

### 4.3 Settings writes

```
settings.set   { namespace, key, value, instance? } -> the record settings.get returns
settings.unset { namespace, key, instance? }
```

A write goes through the same typed request as the settings page's and is
answered once it is saved, with the value then in effect. A value the shell does
not accept is refused. A module's setting is validated against its declaration
([08 §1](08-settings.md)); a provider's setting cannot be unset. Of the `shell`
namespace, `theme.active`, `theme.mode`, `i18n.locale`, `i18n.hour_cycle`,
`i18n.first_day`,
`icons.default_pack`, `fonts.ui_family`, `fonts.base_size`, `fonts.shell_scale`,
`layout.dock_side`, `layout.banner_position`, `outputs.mode`, `outputs.primary` and
`render.backdrop.image` can be written: the ones with a validated writer. Secret
settings, objects and lists that hold one, and those of a module with a protected surface cannot be written.

### 4.4 Module actions

**Status: shipped** on the raw line protocol and as `action.run { surface,
action }`; `action.list` (§3.2) names what exists. On Hyprland the
[global shortcut protocol](10-keyboard.md#5-global-hotkeys) can deliver
the same actions through compositor binds.

Surface commands change visibility; a *module action* asks a module to do one
of the things it offers, such as opening one panel of a surface that has many.
A `ui` module declares each action in its manifest:

```json
"contributes": {
  "actions": {
    "launcher": {
      "label": { "t": "panel.launcher", "fallback": "Apps" },
      "handler": "togglePanel",
      "args": ["launcher"],
      "focus": true
    }
  }
}
```

| Field | Meaning |
| ----- | ------- |
| key | Action id: a lowercase letter, then lowercase letters, digits, `-` or `_` |
| `label` | Localized name (required); `description` is optional |
| `handler` | Function of the module's entry component |
| `args` | Fixed arguments the handler receives (default none) |
| `focus` | After the handler ran, show the surface if it is hidden and give it the keyboard (default `false`). A handler that returns `false` declines it, for example when it closed a panel |

`shell:action:<surface>:<action>` (CLI `mesh-shell action <surface> <action>`)
runs one. `<surface>` is an instance id, module id or alias, as for the surface
commands. The answer is one JSON line once the handler returned:
`{"ok":true,"status":"invoked","surface":…,"action":…}`, or
`{"ok":false,"status":"refused","reason":…}`. The CLI prints the reason and
exits non-zero on a refusal.

Rules:

- Only declared ids run. The caller cannot name a function or pass arguments,
  so the manifest states everything another process can start.
- The handler runs in the module's own environment with the module's grants.
  The caller neither lends nor gains a capability.
- Nothing runs while the session is locked, for a surface stopped after
  repeated failures, or on an `auth-prompt` surface.
- An action runs once per command. When an alias names several surfaces that
  declare it, the command is refused and lists them. A surface shown on several
  outputs runs it on its root instance only.
- Actions belong to active root surfaces. A component embedded in another
  surface cannot be addressed; its host declares the action.
- A JavaScript or TypeScript component names `dispatch` as the handler and its
  own action as the first of `args`. It cannot decline the keyboard, because
  `dispatch` returns nothing to the shell.
- A handler error is recorded like any other and reported as a refusal.
- Without `focus`, a surface the handler itself opens still takes the keyboard,
  as one opened by `shell:show_surface` does.

```
hl.bind("SUPER + D", hl.dsp.exec_cmd("mesh-shell action @island/dynamic-island launcher"))
```

## 5. Testing & tooling consumers

The IPC serves end-to-end tests that drive a real shell semantically, scripts,
and the MCP server. `tools/headless-shell click-text <name>` clicks a control of
a headless test session by its accessible name through `tree.find` and
`element.click` ([testing overview](../testing/overview.md)). `mesh` CLI
subcommands over it (`mesh tree`) are target.

**Shipped in-process:** component tests (`mesh-shell test`, see
[component tests](../testing/component-tests.md)) already drive a surface this
way inside a private headless shell. They resolve elements by the semantic
fields of §3.1 and apply the §4.1 action set through
`ShellComponent::apply_element_action(node_key, action, args)`, the entry the
socket's `element.*` methods call.

## 6. Non-goals

- No screen capture in v1 (`shell.screenshot` stays a separate high
  capability decision).
- No raw input injection (keyboard/pointer event synthesis) — semantic
  actions only.
- No remote (TCP) transport; local socket only. Anything remote wraps the
  socket with its own auth.

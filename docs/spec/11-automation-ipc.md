# 11 — Automation IPC

> Part of the [MESH Specification](README.md).

One capability-gated IPC surface lets external processes observe and drive
the shell: scripting tools, test harnesses, and the MCP server for LLMs
([12](12-mcp.md)). It is deliberately **not** a new model — it re-exposes
existing internals: the semantic tree ([09](09-accessibility.md)), element
actions (the `refs.*` action set, [03 §1](03-components.md)), shell-owned
surface channels, and the settings store ([08](08-settings.md)).

**Status: target**, except where a section says otherwise. The building blocks
are shipped (semantic tree, `ElementAction` routing, shell channels, settings
engine); the automation socket, the JSON-RPC protocol, and the grant flow are
the work.

**Shipped:** a separate private control socket (`mesh.sock`, mode `0600`)
speaks a raw line protocol: one `shell:<command>[:<argument>]` per line,
answered with `ok`, `error …` or one JSON line. `mesh-shell ipc <command>`
sends one. It has no handshake, scopes or client names; the filesystem
permission is its only access control. §4.2 describes its surface, focus, lock
and render-path commands.

## 1. Transport & protocol

- Unix domain socket at `$XDG_RUNTIME_DIR/mesh/automation.sock` (mode
  `0700` directory; socket owned by the user — filesystem permissions are
  the ambient authentication layer).
- JSON-RPC 2.0, newline-delimited, over the socket. Methods are
  request/response; subscriptions deliver JSON-RPC notifications — the same
  "methods + typed events" primitive as the module event bus
  ([01 §4.3](01-module-system.md)).
- `automation.hello` is mandatory first: client name, protocol version,
  requested scopes. The shell answers with granted scopes and the protocol
  version. Versioning is semver; additive = minor.

## 2. Scopes — read and act are separate grants

| Scope | Grants | Privilege |
| ----- | ------ | --------- |
| `automation.read` | Tree snapshots, surface list, settings reads, event subscriptions | `elevated` |
| `automation.act` | Element actions, surface control, settings writes | `high` |

Grants are per client name, persisted as shell settings
(`shell.automation.clients`), with core-owned authorization and a consent flow
on first connect. Trusted presentation needs a separately specified host or
compositor mechanism; this target does not yet establish that a dialog cannot
be spoofed or overlaid ([01 §7](01-module-system.md)). A connection with no
grant can call only
`hello`. Everything an automation client does is attributable in
diagnostics (client name on every logged action).

Modules themselves do not get this IPC — module-side automation is the
normal capability-gated host API. This surface is for *external* processes.

## 3. Read surface (`automation.read`)

### 3.1 Semantic tree

```
tree.snapshot { surface?, include_geometry? } -> { surfaces: [SemanticNode…] }
tree.find     { query } -> [NodeRef…]
```

`SemanticNode` is the accessibility node ([09 §1](09-accessibility.md)):
`node_ref`, role, name, description, value, states, geometry (last-painted
layout box), children. `node_ref` is stable for the node's retained
lifetime: `surface_id` + the retained node key.

`tree.find` accepts structured queries (`role=button`,
`name~="volume"`, `surface=@mesh/navigation-bar#top`) so clients don't
re-implement tree walking.

### 3.2 State reads

```
surfaces.list  {} -> [{ id, module, instance, visible, anchor, layer, geometry }]
settings.get   { namespace, key? } -> effective value + supplying layer
modules.graph  {} -> the mesh.debug.module_graph payload (uses/provides/health)
```

### 3.3 Events

```
subscribe { channels: ["tree.changed", "surface.shown", "surface.hidden",
                       "module.health", "settings.changed", "interface.health/*"] }
```

`tree.changed` is damage-coalesced (per surface, debounced) — a firehose of
per-node diffs is explicitly out of scope for v1.

## 4. Act surface (`automation.act`)

### 4.1 Element actions

Exactly the `refs.*` action set, routed through the same shell paths as
script-initiated actions (synthesized clicks, real focus transfer, shared
scroll offsets, input values):

```
element.click            { node_ref, options? }
element.focus / blur     { node_ref }
element.set_value        { node_ref, value }
element.scroll_into_view { node_ref, options? }
element.scroll_to        { node_ref, top, left?, options? }
```

Actions on stale `node_ref`s fail with a structured error (`stale_node`);
clients re-snapshot and retry. No coordinate-based synthetic input in v1 —
semantic targeting only (this is what keeps automation robust to theme and
layout changes).

### 4.2 Surface control

Thin wrappers over the shell's surface, theme and locale requests (the same
operations scripts reach through `mesh.shell`, `mesh.theme` and
`mesh.locale.set`):

```
surface.show / hide / toggle { surface }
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
focus rules. **Status: shipped** on the raw line protocol.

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
forms are shipped only as `mesh.shell` calls inside the shell. The typed
`surface.*` and `widget.*` methods and `shell.publish` are **target**.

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
settings.set   { namespace, key, value }
settings.unset { namespace, key }
```

Validated against the owning props declaration like every other writer
([08 §1](08-settings.md)).

### 4.4 Module actions

**Status: shipped** on the raw line protocol.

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

When the scopes of §2 land, running an action is part of `automation.act`.

```
hl.bind("SUPER + D", hl.dsp.exec_cmd("mesh-shell action @mesh/dynamic-island launcher"))
```

## 5. Testing & tooling consumers

The IPC is the intended substrate for end-to-end shell tests (drive a real
surface semantically, assert tree state), `mesh` CLI subcommands
(`mesh tree`, `mesh settings` against a running shell), and the MCP server.
One surface to harden instead of three.

**Shipped in-process:** component tests (`mesh-shell test`, see
[component tests](../testing/component-tests.md)) already drive a surface this
way inside a private headless shell. They resolve elements by the semantic
fields of §3.1 and apply the §4.1 action set through
`ShellComponent::apply_element_action(node_key, action, args)`, the entry the
socket's `element.*` methods are to call.

## 6. Non-goals

- No screen capture in v1 (`shell.screenshot` stays a separate high
  capability decision).
- No raw input injection (keyboard/pointer event synthesis) — semantic
  actions only.
- No remote (TCP) transport; local socket only. Anything remote wraps the
  socket with its own auth.

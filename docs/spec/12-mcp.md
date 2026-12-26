# 12 — MCP for LLMs

> Part of the [MESH Specification](README.md).

`mesh-mcp` is a **thin, separate binary** that speaks the Model Context
Protocol on stdio and translates to the automation IPC
([11](11-automation-ipc.md)). It contains no shell logic: no tree walking,
no privileged access, no state but its grant's token. If the IPC can't do it,
MCP can't either — by construction.

**Status: shipped.** [Connecting an agent](../guides/mcp.md) shows the setup.

## 1. Why a separate binary

- The shell process never links an MCP/LLM dependency; protocol churn stays
  out of the core. The binary (`crates/tools/mcp`) depends on `serde_json` only.
- `mesh-mcp` authenticates like any automation client (its own client name,
  its own read/act grants) — the user consents to *the AI client*
  specifically, through the same prompt.
- Any MCP host (Claude Code/Desktop, editors, agent runtimes) configures it
  as a stdio server:

```json
{ "mcpServers": { "mesh": { "command": "mesh-mcp" } } }
```

Flags: `--read-only` (offers no act tool and never requests
`automation.act`), `--client-name` (distinct grants per agent, default
`mesh-mcp`), `--socket` (another shell's automation socket).

It serves MCP revision `2026-07-28`, whose requests name their version in
`_meta`, and the `initialize` handshake of `2025-11-25`, `2025-06-18` and
`2024-11-05`. It connects to the shell on the first tool call, so a host can
start it before the shell runs.

## 2. Tool surface

Deliberately small and semantic. Read tools (need `automation.read`):

| Tool | Maps to | Purpose |
| ---- | ------- | ------- |
| `mesh_tree` | `tree.snapshot` | Semantic tree of one surface or all; the LLM's "eyes" |
| `mesh_find` | `tree.find` | Locate nodes by role/name/surface query |
| `mesh_surfaces` | `surfaces.list` | What exists, where, visible or not |
| `mesh_settings_get` | `settings.get` | Effective value + supplying layer |
| `mesh_modules` | `modules.graph` | Installed graph: interfaces, providers, health, diagnostics |
| `mesh_actions` | `action.list` | Actions modules offer |

Act tools (need `automation.act`):

| Tool | Maps to |
| ---- | ------- |
| `mesh_click` | `element.click` |
| `mesh_focus` | `element.focus` |
| `mesh_set_value` | `element.set_value` |
| `mesh_scroll` | `element.scroll_into_view`, or `element.scroll_to` with `top`/`left` |
| `mesh_surface` | `surface.show/hide/toggle` |
| `mesh_action_run` | `action.run` |
| `mesh_settings_set` | `settings.set`, or `settings.unset` with `unset` |

A result carries the IPC payload as structured content and a text rendering:
an outline with one line per node (role, name, value, states, actions,
reference) for trees and searches, JSON for the rest. LLMs act on names and
roles, not pixels.

A failed call is a tool error in words the agent can act on. A stale node comes
with a "re-run `mesh_tree`" hint. When the shell is not running, the session is
locked, or consent is missing or denied, the text says so and what the user can
do. The first call that lacks a grant waits up to 20 s for the user's answer.

## 3. Semantics over screenshots

The design bet ([09 §7](09-accessibility.md)): an accessible shell is an
AI-legible shell. The MCP server exposes no screen capture in v1; an agent
that can read roles, names, values, and states — and act through the same
semantic actions users' keyboards trigger — is more reliable than one
guessing at pixels, and the permission story stays clean.

## 4. Safety posture

- Read vs act granted separately; `--read-only` for observation agents.
- Every action carries the client name into shell diagnostics — "what did
  the agent do" is answerable from the debug panel.
- Password fields, the lock screen, consent prompts and secret settings are out
  of reach ([11 §2.3](11-automation-ipc.md#23-what-automation-never-reaches)).
- The server tells the agent to treat text shown in the shell as data. This
  lowers the risk that a notification or window title steers an agent; it does
  not remove it. Prefer `--read-only` for agents that handle untrusted content.
- No raw input synthesis, no arbitrary channel publishes, no settings-file
  writes outside validation — inherited from the IPC's non-goals
  ([11 §6](11-automation-ipc.md)).
- The limits of grants are those of the IPC
  ([11 §2.4](11-automation-ipc.md#24-what-this-does-not-protect-against)).

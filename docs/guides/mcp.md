# Connecting an AI agent

`mesh-mcp` lets an agent read and operate the running shell: list panels, find a
button, click it, change a setting. The contracts are
[automation IPC](../spec/11-automation-ipc.md) and
[MCP](../spec/12-mcp.md).

## Set up

Build the server beside the shell:

```bash
cargo build --release -p mesh-tools-mcp      # target/release/mesh-mcp
```

Add it to Claude Code, for every project:

```bash
claude mcp add --scope user mesh -- /path/to/mesh-mcp --client-name claude-code
```

Other hosts take the same command in their MCP configuration:

```json
{ "mcpServers": { "mesh": { "command": "/path/to/mesh-mcp", "args": ["--client-name", "my-agent"] } } }
```

Give each agent its own `--client-name`; access is granted and removed by name.
Add `--read-only` for an agent that should only look.

## Allow it

The agent's first tool call opens a prompt on the desktop. Choose whether it may
read, or read and control. The call waits 20 seconds; after that the agent is
told to call again once you have answered.

The prompt needs a `high` capability, which you approve once in
`config/module.json` under `mesh.capabilityApprovals`:

```json
"@mesh/automation-consent": ["shell.surface", "theme.read", "locale.read", "service.automation.read", "service.automation.consent"]
```

Without that approval, or to allow an agent beforehand, use a terminal:

```bash
mesh-shell automation grant claude-code          # read only
mesh-shell automation grant claude-code --act    # read and control
```

## Review and remove

Settings > Privacy & Security lists the programs with access.
`mesh-shell automation list` and `mesh-shell automation revoke <client>` do the
same. Removing access applies at once. The log and the debug inspector's method
calls show every action under the program's name.

## What to know

- An agent cannot read or fill password fields, use the lock screen, or answer
  a permission prompt. While such a prompt is open, it cannot act at all.
- Control is nearly as powerful as sitting at the keyboard: an agent can open
  the launcher and start programs.
- Text in notifications and window titles reaches an agent that reads the shell.
  Someone else may have written it, so an agent can be misled by it.
- Access is not a sandbox. An agent that can run terminal commands as you can
  also grant itself access; limit its terminal if that matters.

## When it does not work

| The agent reports | Do |
| ----------------- | -- |
| The shell is not running, or is a build without automation | Start or restart the shell; `mesh-shell automation list` says whether the socket is up |
| Permission is missing | Answer the prompt, or run the command the message names |
| The user denied access | `mesh-shell automation grant <client>`; otherwise it may ask again after ten minutes |
| The desktop is locked | Unlock it |
| A prompt only the user may answer is open | Answer or close it |

To talk to a shell on another socket, such as a headless one, start the server
with `--socket <path>` or `MESH_AUTOMATION_SOCKET`.

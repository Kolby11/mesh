# MESH as the authentication agent

Programs such as `pkexec`, `systemctl`, `run0`, NetworkManager and GParted ask
polkit for administrator access. polkit passes the question to the session's
*authentication agent*, which asks the user. MESH can be that agent: the
request appears as a dialog of the active shell.

The contract is in [01 §5.4](../spec/01-module-system.md#authentication-agent).

## What is needed

- polkit, running as the system's `polkitd`.
- A shell whose composition includes `@mesh/auth-prompt`. Every shipped one
  does.
- No other agent in the session. polkit accepts one per session, and MESH only
  ever takes a free slot: it never stops or replaces another agent. While one is
  registered, MESH waits and takes over once that agent leaves.

`shell.auth_agent.enabled` (Settings › Privacy, "Ask for administrator access")
turns the agent off. It is on by default, because it does nothing in a session
that already has an agent, and without one every request fails.

## Handing the session over from another agent

Desktops commonly start `polkit-gnome`, `polkit-kde`, `hyprpolkitagent` or
`lxqt-policykit`. Stop that agent from starting; MESH then registers within a
minute, or at once when the shell starts.

On NixOS, remove the unit that starts it. For a unit written in the system
configuration, delete it or disable it:

```nix
systemd.user.services.polkit-gnome-authentication-agent-1.enable = false;
```

then rebuild and stop the running copy:

```bash
sudo nixos-rebuild switch
systemctl --user stop polkit-gnome-authentication-agent-1.service
```

With an agent started by the compositor, remove its `exec-once` line. With one
started by a desktop entry, disable the entry in Settings › Startup apps.

Keep the old agent's package installed until MESH has answered a request.

## Checking it

```bash
pkexec true
```

The dialog names the program that asked (`pkexec`), its command and the action
id. Cancel it: `pkexec` prints that the request was dismissed.

If another agent's window appears, or `pkexec` reports that no agent is
available, look at what the shell logged:

| `mesh.auth-agent` `status` | Meaning |
| --- | --- |
| `registered` | MESH answers this session's requests |
| `other_agent` | Another agent holds the session; MESH retries |
| `disabled` | `shell.auth_agent.enabled` is off |
| `no_prompt` | The active profile has no working `role: "auth-prompt"` root, or the module lacks the `service.auth-agent.respond` grant |
| `no_helper` | polkit's `polkit-agent-helper-1` was not found, or is not a root-owned set-user-ID program |
| `no_polkit` | `polkitd` is not on the system bus |
| `no_session` | logind has no graphical session for this user |
| `registering` | Registration is in progress |

## Writing your own dialog

Copy `@mesh/auth-prompt` or start from a component with
`"surface": { "role": "auth-prompt" }`, the capabilities
`service.auth-agent.read` and `service.auth-agent.respond`, and
`"minRuntime": 2`. Draw `request` and put a `<password>` in the tree. Bind its
`value` and `oninput` like any field: the script receives one `•` per typed
character, never the text. Show the program, the command and the action id; they
are the user's only evidence of who is asking.

`h.service("mesh.auth-agent", …)` gives a
[component test](../testing/component-tests.md) a request to draw.

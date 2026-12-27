# Configuration

## Current development configuration

The checked-in shell currently uses these files:

| File | Purpose |
| --- | --- |
| `config/module.json` | Installed catalog, grants/trust configuration, and legacy provider/layout fallback |
| `config/active-profile` | Optional pointer selecting the active profile |
| `config/profiles/<id>.json` | Root instances, provider/resource choices, and sparse profile overrides |
| `config/settings.json` | Shared namespaced preference overrides beneath profile-specific values |

The root graph is also a canonical `module.json`; `mesh.schemaVersion`
distinguishes it from an installable module manifest.

With an active profile, the installed catalog supplies availability and the
profile supplies composition. Without it, root-graph provider/layout decisions
remain the legacy fallback. Core resolves shared preferences, profile overrides,
and instance values without copying defaults into storage. See
[Settings](../spec/08-settings.md) and [Profiles](../spec/01-module-system.md#53-shell-profiles-and-live-switching).

CLI and shell use the same core configuration paths and lock. An explicit
`MESH_MODULE_GRAPH_PATH` selects the root graph; shared settings default to
that graph's directory unless `MESH_SETTINGS_PATH` selects another file. A
checkout uses `config/module.json` by default; installed builds fall back to
`$MESH_HOME/module.json` (`~/.mesh/module.json`).

Since runtime revision 8, the checkout uses `mesh.modulesDir: "../modules"`
for the shipped desktop and `mesh.installDir: "modules"` for packages and
local forks. An install creates `config/modules/` on first use. Editing
the shipped sources still triggers reload. To use the split in your own
graph, choose a separate relative installation directory below the graph,
leave `mesh.modules` empty and give local modules their own scope. Existing
graphs without `installDir` keep their current layout.
Changing this setting leaves files in place. If you already manage
packages in `modulesDir`, keep that configuration until the packages
have their own directory.

`mesh-shell config show` and locale inspection show the effective active
profile settings, including composition defaults. `config path` prints the
active profile file, or the shared settings file in legacy mode. `config eject`
and `config reset` modify only that active layer; they do not copy or erase
shared preferences when a profile is selected.

The settings engine and scoped storage are built-in core services. Settings and
devtools UI are ordinary components using their APIs. Module-owned saved data
(`self.storage`), persisted user preferences, and script-controlled runtime props
are distinct; a temporary prop assignment does not save a preference. See
[Platform Philosophy](../spec/00-philosophy.md#6-user-preferences-and-runtime-control).

## Using packages supplied by another package manager

With runtime revision 7 or later, add selected directories to the root
`module.json`. Choose reviewed packages. When no profile is active,
discovery enables modules unless you list their IDs in `disabled`.

```json
{
  "mesh": {
    "schemaVersion": 1,
    "modulesDir": "modules",
    "readOnlyRoots": ["/usr/share/mesh/packages"]
  }
}
```

Each directory can hold one module, one bundle or a collection. Choose
existing directories whose packages use their own scope. The `@mesh`
scope is reserved for the shipped catalog. MESH skips system-wide
searches by default.
Run `mesh-shell list` to see which modules came from each root. Resolve any
duplicate IDs before loading the graph. Use the supplying package manager
for upgrades. To edit an individual module, run
`mesh-shell module fork @example/panel --as @local/panel`.

On Nix, the flake exposes a helper that copies selected source trees into
one output. Pass the resulting store directory directly to the graph.
MESH rejects symlink farms and symlinks inside packages.

```nix
let
  packages = inputs.mesh.lib.mkReadOnlyRoot {
    inherit pkgs;
    sources = [ ./reviewed-bundle ./standalone-module ];
  };
in {
  mesh.readOnlyRoots = [ "${packages}/share/mesh" ];
}
```

Keep the output referenced by your deployment and update the path in
your writable graph when the store path changes. The helper does not
install or activate a desktop. See the [discovery and permission
checks](../spec/02-installation.md#distribution-roots).

## The settings file

One document, keyed by namespace. `shell` holds core preferences; every other
top-level key is a module id (`@scope/name`) or an interface id (`mesh.audio`):

```json
{
  "schemaVersion": 1,
  "shell": {
    "theme": { "active": "gruvbox-dark" },
    "icons": { "default_pack": "@mesh/icons-material-symbols" }
  },
  "@mesh/navigation-bar": {
    "surface": { "anchor": "bottom" },
    "props": { "global": { "density": "compact" } }
  }
}
```

It is **sparse**: a key exists only where the user changed something. Defaults
come from the module's own `module.json` (`mesh.surface`) and its `<props>`
declarations, never from a copy in this file — so a module that changes its
defaults in an update still reaches a user who never overrode them. Deleting a
key restores the declared default.

Because the file is sparse, a module you have never configured has no entry to
edit. `mesh-shell config eject <module-id>` writes that module's *current,
effective* surface placement in, ready to hand-edit:

```console
$ mesh-shell config eject @mesh/quick-settings
$ mesh-shell config show @mesh/quick-settings
$ mesh-shell config reset @mesh/quick-settings   # back to declared defaults
```

Ejected values are pinned by definition — they are now user overrides, so later
changes to the module's own defaults no longer reach them. Author-only manifest
capabilities such as `mesh.surface.promotable` remain in the module manifest and
are not emitted into user settings.

Settings are watched: editing the file re-applies theme, locale, surface
placement, and module props to the running shell without a restart.

### Calendar preferences

In Settings → Language & Time, choose **First day of the week**. Desk,
XP, Frost, Glass, Zenith, Bubblegum, Dynamic Island, Material, Graphite,
Kiln, Prose and Lickintosh use the same choice.
Use Page Up, Page Down and Home inside the Desk, XP and Frost calendars
to go back a month, advance a month or return to today.

`shell.i18n.first_day` accepts `monday`, `sunday` or `saturday`. The active
profile overrides the shared setting. If neither has a value, MESH uses
the earlier Settings preference when present and otherwise starts weeks
on Monday. This choice leaves ISO week numbers unchanged.

```json
{ "shell": { "i18n": { "first_day": "sunday" } } }
```

### Layout preferences

`shell.layout` holds where-things-sit choices that are yours rather than a
layout's. Set a default for every shell here, and override it for one shell in
that profile's `settings`:

```json
{ "shell": { "layout": { "dock_side": "left" } } }
```

```json
{ "from": { "module": "@mesh/phosphor-desktop" },
  "settings": { "shell": { "layout": { "dock_side": "layout" } } } }
```

| Key | Values | Meaning |
| --- | --- | --- |
| `dock_side` | `left`, `right`, `layout` (default) | Side for a dock the layout designed on a side edge. When it differs from the design the whole layout is mirrored left to right; `layout` keeps the design. In a profile, omit the key to follow your default |
| `banner_position` | `top-left`, `top-right`, `bottom-left`, `bottom-right`, `layout` (default) | Corner for floating banners after mirroring. `layout` follows the preset. Pinned banners and popups attached to another surface stay in place. |

The dock preference leaves shells whose dock sits on the top or bottom edge,
or that tag no root as their dock, unchanged. A root you placed yourself (a `surface` block in the
profile) keeps its anchor. Settings › Desktop presets edits both layers and shows
which one is in effect. See
[08 §1.2](../spec/08-settings.md#12-user-layout-preferences).

### Notifications

In Settings → Notifications, pick the default banner position. Expand the
banner section to override it for one preset. Glass banners stack from the
selected corner. The Windows XP balloon stays attached to its tray icon.
Opening the Windows XP or Frost tray bell shows the notification centre.
Choose **Clear all** inside the centre to dismiss the entire list.

Turn on **Group by app** to keep messages together. **Banner previews** can show
the full message, just the app or a generic alert. These choices also apply
to desktop previews. Opening the unlocked inbox still shows full messages.
**On lock screen** starts at **Count only**. Selecting
**Latest title** makes that text visible to anyone near a supported lock screen.
**Hide** removes the widget entirely.

For example, the following settings group by app, keep just the app name on
banners and hide notifications while locked.

```json
{
  "@mesh/freedesktop-notifications": {
    "group_by_app": true,
    "banner_content": "app",
    "lock_screen_content": "hide"
  }
}
```

### Camera and microphone activity

Settings → Privacy & Security shows the connections PipeWire reports.
**Camera and microphone indicators** shows a small badge on supported
bars by default. It follows active capture links, independently of any
recording presets. A muted microphone can still have an active connection.
Turning the badge off leaves applications' permissions and device access
unchanged.

The camera check needs the provider's optional `wpctl inspect` grant and
an identifiable V4L2 or libcamera source. An unknown video source could
be a screen share. Direct device access may bypass PipeWire, so an empty
badge cannot guarantee that no application is recording.

### Computer name

In Settings → About, **Rename this computer** requests a static hostname.
It changes neither a Bluetooth alias nor a user account. Choose a single
lowercase label with letters, digits and internal hyphens, at most
63 characters, excluding `localhost`.

The button is read-only by default. A deployment that allows hostname
changes must grant `service.device.rename` to `@mesh/settings` and the
specific `exec.argv:busctl` entry for `SetStaticHostname` from
[`@mesh/device-info`](../../modules/backend/device-info/module.json) to
that provider. The system can still require administrator authentication
or refuse the change. On a declaratively managed NixOS machine, set
`networking.hostName` in the system configuration for a persistent change.

### Editor support

`mesh-tools-lsp` serves `config/settings.json` (and `$MESH_HOME/settings.json`)
as well as module manifests. It completes namespaces, keys, and enum values,
documents them on hover, and reports unknown keys, wrong types, and invalid
enum values as you type — the same rules the store applies at load time, from
the same field tables.

Values that depend on what is installed are discovered from the workspace and
offered as suggestions: themes for `shell.theme.active`, locales with a catalog
for `shell.i18n.locale`, icon packs for `shell.icons.default_pack` and
`<module>.icons.use_packs`, and installed module and interface ids as
top-level namespaces. Suggestions are never enforced — a theme or pack may
live outside the scanned workspace — so an unrecognized one is offered no
warning, while an invalid enum value still is.

## Current user paths

Module-path helpers currently default `MESH_HOME` to `~/.mesh`. Under that
directory, the module package layer expects:

```text
~/.mesh/
├── module.json
├── modules/
├── settings.json
└── themes/
```

The running development shell resolves its installed graph from the repository
`config/module.json`; `config/active-profile`, when present, selects the profile
under `config/profiles/`. The profile model and live switching are shipped.
Profiles with `from` inherit composition roots, settings, resources and slots at
startup and during live switches; keep only user deltas in the profile.
Settings → Desktop presets shows each saved profile as a layout and theme.
Use Appearance to change the theme while keeping the current layout.
Switch presets without restarting with `mesh-shell profile use desk`,
`mesh-shell profile use glass`, or `mesh-shell profile use orbit`. Orbit provides
a floating media and clock island, workspace controls, and desktop cards. Its
usage card reads `mesh.system`. Its activity card reads the optional
`mesh.insights` interface and its market card the optional `mesh.quotes`
interface; each says so while its provider is off. Set `@mesh/modern-insights`
`enabled` to collect activity and `@mesh/coinbase-quotes` `enabled` to fetch
quotes (`instrument` picks the Coinbase Exchange product, `BTC-USD` by default). The running shell acknowledges the committed
switch; a rejected candidate leaves the current shell active. A composition's
theme recommendation applies when no shared user theme is selected; pin a
profile-specific theme in its `settings.shell.theme` when desired.

## Sharing a desktop layout

Save a profile outside the installed profiles and module directories, then
send the resulting JSON file to another machine. Choose a new filename
for each export.

```sh
mesh-shell profile export glass --out glass.profile.json
```

On the receiving machine, check that the required modules and bundles
are installed. Review any missing packages with the usual installer before
retrying. The file names dependencies by ID and version range. It cannot
install code or grant permissions.

```sh
mesh-shell profile import glass.profile.json --as shared-glass --dry-run
mesh-shell profile import glass.profile.json --as shared-glass
mesh-shell profile show shared-glass
```

Import leaves the current desktop active and never replaces an existing
profile. Select the new layout when ready with
`mesh-shell profile use shared-glass`. Choose a local wallpaper and review
monitor assignments and keyboard preferences. These stay on each
computer. The [portable settings rules](../spec/08-settings.md#portable-preferences)
describe what travels with the layout.

### Creating a reusable shell

To turn the layout into editable bundle source, choose an unused module ID
and a new directory outside the installed module trees. Review it through
the package installer without applying changes.

```sh
mesh-shell profile bundle glass --as @alice/studio --out ./studio
mesh-shell install ./studio --dry-run
```

The command writes `studio/bundle.json` and `studio/shell/module.json`
locally. Nothing is published or activated. The new shell extends the
original composition and refers to its dependencies by ID. Dock and banner
preferences become anchors. Theme selection names a theme module, leaving
the variant, mode and token overrides to each user. For a profile with
dependency forks or stale overrides, use the JSON exchange above.

Open `studio/bundle.json` with the MESH language server to see completion
and help for [distribution fields](../spec/02-installation.md#10-distributing-a-set-of-modules).
It highlights invalid member paths and dependency ranges while you type.
Run the dry run again after editing to check the files on disk.

## Frontend visual-effect settings

UI modules declare editable visual knobs in their root `<props>` block.
Author defaults may reference theme tokens; user overrides are stored in that
module's namespace under `props.global`, or under `props.instances` for one
component instance. Shared overrides live in `config/settings.json`; generated
settings writes use the active profile's sparse overrides. For example:

```json
{
  "@mesh/navigation-bar": {
    "props": {
      "global": {
        "blur_enabled": true,
        "blur_radius": "18px",
        "blur_background": "rgba(24, 26, 34, 0.28)"
      },
      "instances": {
        "@mesh/navigation-bar/import:audio": {
          "blur_radius": "24px"
        }
      }
    }
  }
}
```

The shipped themes provide `--effect-backdrop-blur-*-radius` and
`--effect-backdrop-blur-*-background` defaults. Component CSS decides which
elements emit compositor blur regions. Compositor-wide kernel quality (for
example Hyprland's blur size and pass count) remains compositor configuration;
the Wayland blur protocol carries regions but no per-surface kernel settings.

## Keyboard layouts

Open Settings → Keyboard to select the active keyboard layout. Add layout
searches the installed XKB catalog by name, code or variant. Move a layout
up or down to change the switching order. Keep at least one layout that
can type your password. The supported switching shortcuts are Alt+Shift,
Ctrl+Shift, Super+Space and Ctrl+Space. None removes the XKB group switch
while preserving other options.

On Hyprland these changes apply to the running compositor. MESH remembers
the list and shortcut independently across restarts without editing the
compositor configuration. Choose **Restore previous keyboard settings**
to undo those overrides. A custom keymap file or a separate layout for
the main keyboard is managed in Hyprland.

## Session lock

`mesh-shell lock` locks the session through `ext-session-lock-v1` and shows the
profile's lock screen (`@mesh/lock-screen`, in every shipped composition; any root declaring
`mesh.surface.role: "lock"`). Unlocking checks the password with PAM. MESH uses
the `mesh-lock` PAM service when `/etc/pam.d/mesh-lock` exists and `login`
otherwise, and refuses to lock when neither exists. The command waits until
the compositor confirms the lock and prints `locked`; a refused lock exits
non-zero with the reason. On NixOS declare the service in the system
configuration:

```nix
security.pam.services.mesh-lock = {};
```

Bind the command in Hyprland (Lua configuration) and let an idle daemon call it:

```lua
hl.bind("SUPER + L", hl.dsp.exec_cmd("mesh-shell lock"))
```

```ini
# hypridle.conf
general {
    lock_cmd = mesh-shell lock
    before_sleep_cmd = mesh-shell lock
}
```

The lock holds until a password is accepted. If the lock screen's script
fails, a core fallback (dark backdrop, a field whose dots count what you type)
keeps the session locked and still accepts the password; Enter submits.
[01 §5.4](../spec/01-module-system.md#session-lock) states the full contract.

## Administrator access

When no other polkit agent runs in the session, the shell asks for the password
that `pkexec`, `systemctl` and similar programs need, in a dialog of the active
profile. `shell.auth_agent.enabled: false` turns that off.
[MESH as the authentication agent](../guides/authentication-agent.md) explains
how to hand a session over from `polkit-gnome` and similar agents.

## Environment variables

| Variable | Current use |
| --- | --- |
| `MESH_HOME` | Overrides the module/configuration home; the module loader requires an absolute path |
| `MESH_SETTINGS_PATH` | Overrides the settings file path |
| `MESH_IPC_SOCKET` | Overrides the Unix IPC socket path |
| `MESH_BACKEND` | Forces a presentation backend: `layer-shell`, `dev-window`, or `testing` (in memory, no display; used by `mesh-shell test`) |
| `MESH_RENDER_GPU` | `0` paints every surface on the CPU and presents SHM buffers |
| `MESH_ACCESSIBILITY` | `0` publishes no accessibility tree on the AT-SPI bus ([09 §3](../spec/09-accessibility.md#3-accesskit-integration)) |
| `MESH_GPU_INJECT_FAULT` | Test hook: `stall:<render>:<ms>` or `error:<render>` plants one fault in the scene worker ([GPU fault recovery](../renderer-ownership.md#gpu-fault-recovery)) |
| `MESH_APP_LAUNCH_WRAPPER` | Command prefixed to every app launch, split on whitespace (for example `uwsm app --`) |
| `RUST_LOG` | Controls tracing filters through `tracing-subscriber` |

## Module manifests

Every installable module uses `module.json`:

```json
{
  "name": "@alice/example",
  "version": "0.1.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "ui",
    "entry": "src/main.mesh"
  }
}
```

See [Module System](../spec/01-module-system.md) for the complete shipped and
target schema.

## Target profile configuration

The accepted target introduces named shell profiles stored with editable module
source. Profiles will define root component instances, surface placement,
ambiguous provider bindings, resources, root services, and profile-specific
overrides. Component dependencies will infer required services.

Configuration will use layered scope:

1. module-declared default;
2. shared user default;
3. profile override;
4. component-instance override.

Durable service data will remain service-owned and shared unless the service
declares another scope. The exact profile file schema and migration from the
current repository graph remain backlog work.

Source discovery uses the checkout, `$MESH_HOME/modules` and the system module
roots. TOML `config.toml` is no longer loaded; package availability and desktop
choices belong to the canonical root graph and profiles.

## Customizing public style parts

Expose an element from a module with `part="frame"`, then add CSS to the active
profile's `settings.shell.theme.stylesheet` string:

```json
{
  "settings": {
    "shell": {
      "theme": {
        "stylesheet": "@mesh/navigation-bar::part(frame) { border-radius: 12px; }"
      }
    }
  }
}
```

Merge this into the existing profile settings. Changes reload live; invalid CSS
leaves the previous live style intact. User rules override component and inline
styles and may use theme variables and pseudo-states, such as
`@mesh/navigation-bar::part(volume-button):hover { opacity: 0.8; }`. Only named
public parts in the owning module match. An empty stylesheet clears the profile's
customization. LSP completes public parts; `mesh-shell config doctor` reports
removed or missing targets. See [the styling contract](../spec/04-styling.md#44-public-style-parts-and-user-stylesheets).

## Dark Modern

Select **Dark Modern** in Settings → Desktop presets or run
`mesh-shell profile use dark-modern`. Hover over the clock to expand the
player, click the compact clock to pin it, and click the large clock to close.
The gauge opens hourly, seven-day and thirty-day screen time. The profile
uses the Ink theme and the local wallpaper named in its profile JSON.

The player prefers Spotify and falls back to another MPRIS player. The
`@mesh/modern-insights` setting `spotify_lyrics` enables LRCLIB searches
with the current Spotify title and artist. Duration matching happens locally.
The lock screen keeps playback controls when no timed lines match.

While enabled, the collector samples foreground application classes every
15 seconds and stores hourly totals for up to 30 days in
`$XDG_STATE_HOME/mesh/dark-modern/hours.json` (normally under
`~/.local/state`). The cards use public BTC/USD candles from Coinbase or
Kraken, local Git commits under `~/projects`, and distinct assistant response
IDs in local Claude Code logs over five hours. The last figure measures replies,
not account limits. Set `enabled` to false for this provider to stop collection.
The helper uses Python 3, curl, playerctl, git, loginctl and hyprctl.

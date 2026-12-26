# 13 — Sounds

> Part of the [MESH Specification](README.md).

A sound theme is a semantic resource like an icon pack ([05](05-icons.md)) or
a font pack ([06](06-fonts.md)): code names a **cue**, a theme maps the cue to
an audio file, and core resolves the mapping. Which event makes a sound, and
when, belongs to the `mesh.sounds` provider.

| Who | Does |
| --- | --- |
| Sound pack or XDG sound theme | Maps cue names to files |
| Core | Validates packs, orders the chain, resolves each cue to a file and a gain, stores the selection |
| `mesh.sounds` provider (`@mesh/pipewire-sounds`) | Observes services, applies switches, do-not-disturb and rate limits, plays |
| Any module | May ask for a cue with `sounds.play(cue)` |

Status: **shipped**, except where a section says otherwise.

## 1. Cues

Cue names follow the freedesktop Sound Naming Specification where it has one.
A name is lowercase words, digits and inner hyphens, at most 64 bytes.

| Group | Cues |
| --- | --- |
| Notifications | `notification`, `notification-low`, `notification-critical`, `message-new-instant`, `message-new-email`, `phone-incoming-call` |
| Alerts | `complete`, `complete-download`, `alarm-clock-elapsed`, `battery-low`, `battery-caution`, `battery-full`, `authentication-error`, `dialog-information`, `dialog-question`, `dialog-warning`, `dialog-error`, `bell`, `bell-terminal`, `bell-window-system` |
| Devices and captures | `device-added`, `device-removed`, `network-connectivity-established`, `network-connectivity-lost`, `power-plug`, `power-unplug`, `screen-recording-start`, `screen-recording-stop`, `screen-capture`, `camera-shutter` |
| Session | `desktop-login`, `desktop-logout`, `desktop-screen-lock`, `desktop-screen-unlock` |
| Feedback | `audio-volume-change`, `brightness-change`, `button-pressed`, `trash-empty` |
| Windows and menus | `window-new`, `window-close`, `menu-popup`, `menu-popdown` |

A theme may add other names. A cue a theme lacks falls back to its built-in
stand-ins (`notification-critical` → `notification` → `message-new-instant` …)
and then to the name without its last `-word`.

## 2. The `sound-pack` module kind

```json
{
  "name": "@me/sounds-wood",
  "version": "0.1.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "sound-pack",
    "minRuntime": 2,
    "sound_pack": {
      "id": "wood",
      "label": "Wood",
      "inherits": "ocean",
      "cues": {
        "notification": "sounds/knock.oga",
        "notification-critical": { "file": "sounds/knock.oga", "gain": 1.0 },
        "notification-low": { "cue": "notification", "gain": 0.6 },
        "device-added": { "host": "freedesktop/device-added" },
        "window-new": { "silent": true }
      }
    }
  }
}
```

A cue is a file in the module, or an object with exactly one of `file`, `cue`
(another cue of this pack), `host` (`<XDG theme>/<sound>`) or `silent`, and an
optional `gain` from 0 to 1. `inherits` names an XDG sound theme asked for what
the pack does not have. A `silent` cue ends the lookup, so a theme can decide
that an event makes no sound.

The manifest is rejected for a malformed name, a path that leaves the module, a
gain out of range or an object with no single target. A file is checked when
the pack loads: a regular Ogg, FLAC or WAV file of at most 2 MiB, inside the
module after resolving links. A cue whose file fails is dropped with a
`sound_pack_invalid` diagnostic on the module; the other cues still play.

## 3. Resolution

Themes are asked in this order. Each is asked for the cue **and all its
stand-ins** before the next one, so a theme keeps its own voice:

1. `shell.sounds.theme`, the user's choice: a sound pack's module id or an XDG
   sound theme id;
2. the active theme's `recommends.sounds`, first installed entry first;
3. the profile's or composition's `resources.sounds` chain;
4. the XDG themes those packs inherit;
5. the XDG theme `freedesktop`.

`recommends.sounds` is read live and writes no setting, unlike the icon and
font recommendations ([04](04-styling.md)): without a user choice the sounds
follow the theme. XDG themes are read from `sounds/<theme>/` in the user data
directory and the system data directories, including `Inherits` and
`<name>.disabled` markers.

Every installed sound pack is available to choose; the composition only decides
the default. `mesh.theme` state carries `system_resources.sound_theme` (the
user's choice or null), `active_sound_theme` and `sound_themes` (`id`, `name`,
`kind` `pack` or `host`). `mesh.theme.set_sound_theme(theme_id)` stores the
choice; an empty id clears it.

## 4. The provider contract

A provider granted `sound-theme.read` reads the resolved table from
`mesh.config().__shell.sound_theme`: `{ id, label, cues = { [cue] = { path,
gain } } }`. A theme change arrives as a settings refresh. The same capability
adds `mesh.check_sound_file(path)`, which returns the canonical path of an
absolute path that passes the checks of §2, or nil.

`mesh.sounds` 2.0:

| Member | Meaning |
| --- | --- |
| `available`, `theme`, `cues` | Whether anything can play, the theme in effect, the cues it resolves |
| `play(cue)` | Play a cue if the switches, do-not-disturb and rate limits allow it. A cue they silence still succeeds |
| `preview(cue)` | Play a cue because the user asked to hear it: only the volume applies |

Both methods need `service.sounds.play`.

## 5. What plays, and when

`@mesh/pipewire-sounds` observes other services
([observation](../modules/backend-events.md#observing-other-services)) and is
the only place where an event becomes a sound. A surface that shows the same
event must not play a cue for it.

| Observed | Cues | Default |
| --- | --- | --- |
| `mesh.notifications` `PopupShown` | Critical, low or by category (`im`, `email`, `call`, `device`, `network`, `transfer`), else `notification` | on |
| `mesh.power` | `battery-low` at 15 %, `battery-caution` at 5 %, `power-plug`, `power-unplug` | on |
| `mesh.session-lock` | `authentication-error` | on |
| `mesh.bluetooth`, `mesh.recorder` | `device-added`/`-removed`, `screen-recording-start`/`-stop` | on |
| Shell start, `mesh.session-lock` | `desktop-login`, `desktop-screen-lock`, `desktop-screen-unlock` | off |
| `mesh.audio`, `mesh.brightness` | `audio-volume-change`, `brightness-change` | off |
| `mesh.wm` | `window-new`, `window-close` | off |

Reading notifications is an elevated capability: without that grant the
provider starts and plays everything except notification sounds.

Observing creates no demand, so Bluetooth cues follow only while something
shows Bluetooth state. The first state after a start, a provider change or a
pause is a baseline and makes no sound.

**Notifications.** `PopupShown` fires once for each notification that pops up,
whichever shell shows it. `suppress-sound` and a muted application silence it.
Hints are untrusted: `sound-name` plays only if the theme resolves that name;
`sound-file` plays only when the user turned on `app_sound_files` and the file
passes the checks of §2. Otherwise the cue is chosen as above.

**Do-not-disturb** silences notifications, device cues, window cues and
`battery-low`. A critical notification still sounds unless the user turns
`critical_in_dnd` off. Critical battery, alarms and failed authentication sound.

**Limits.** One notification sound per 800 ms, the same cue at most every
120 ms, a burst of four cues refilled at two a second, three players at once.

Provider settings live in the `@mesh/pipewire-sounds` namespace: `enabled`,
`volume` (0–100, applied squared), `notification_enabled`, `critical_in_dnd`,
`app_sound_files`, `alert_enabled`, `device_enabled`, `session_enabled`,
`feedback_enabled`, `window_enabled`, `battery_low_level` and
`battery_critical_level`. Settings > Sound edits all but the two levels.

Playback runs `pw-play --media-role Event` directly, without a shell; the grant
fixes every argument except the gain and the file.

## 6. Shipped themes

`@mesh/sounds-calm` (the default), `-glass`, `-terminal`, `-millennium`,
`-timber` and `-pocket`. Every sound is synthesized by `tools/sounds`; no
recording is included. Each shipped composition and theme names the one that
suits it. See the [authoring guide](../guides/sound-themes.md).

## 7. Not shipped

- **Target:** `screen-capture` has no source: no shipped service takes
  screenshots. A module that does can call `sounds.play("screen-capture")`.
- **Target:** cues for failed administrator authentication. `mesh.auth-agent`
  state is readable only with a capability this provider should not hold.
- `menu-popup`, `menu-popdown`, `button-pressed`, `desktop-logout` and
  `battery-full` resolve and can be played, but nothing plays them.

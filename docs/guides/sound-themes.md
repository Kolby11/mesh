# Make a sound theme

A sound theme is a `sound-pack` module: audio files and a `module.json` that
maps cue names to them. [13 — Sounds](../spec/13-sounds.md) defines the cues,
the manifest and the lookup order.

## Start one

1. Copy `modules/sound-packs/calm`, change `name`, and give `sound_pack` your
   own `id` and `label`.
2. Put Ogg Vorbis, FLAC or WAV files in `sounds/` and list them under `cues`.
3. Choose it in Settings > Sound and press the preview buttons.

You do not need every cue. `notification`, `notification-critical`, `complete`,
`dialog-warning`, `dialog-error`, `device-added` and `device-removed` cover most
of what plays by default; missing cues use a related one. To keep an event
quiet use `{ "silent": true }`.

## Make it pleasant

- Keep notifications under a second and feedback cues under 100 ms.
- Give every cue the same loudness within its group. The shipped themes aim at
  these momentary maxima: alerts −18 LUFS, notifications and session −21,
  devices −24, feedback −30, with true peaks at or below −1 dBTP.
- Start and end at silence, otherwise the file clicks.
- Make pairs related: `device-removed` can be `device-added` reversed in pitch.
- Use only sounds you made or may redistribute.

Measure a file with:

```sh
ffmpeg -nostdin -hide_banner -i sounds/notification.oga -af ebur128=peak=true -f null -
```

## Recommend it

A theme names sound packs in `recommends.sounds`; a composition in
`compose.resources.sounds`, with the pack in `uses.modules`. Both are ordered
lists, and the user's own choice always wins.

## The shipped themes

`tools/sounds/generate.py` renders them from `synth.py` (instruments) and
`scores.py` (notes). The result is deterministic. After a change run:

```sh
python3 tools/sounds/generate.py           # render every theme, or name some
python3 tools/sounds/generate.py --check   # loudness, peaks, sizes, manifests
```

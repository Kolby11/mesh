#!/usr/bin/env python3
"""Render the sound packs in modules/sound-packs from the scores in scores.py.

Every sound is synthesized here; nothing is sampled. The samples are the same
on every run, and the Ogg files are too for one libvorbis version.

Usage: tools/sounds/generate.py [--check] [pack...]
  --check  measure the committed files instead of writing them
Needs ffmpeg with libvorbis. See docs/guides/sound-themes.md.
"""

import array
import json
import re
import subprocess
import sys
import tempfile
import wave
import zlib
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import scores
import synth

ROOT = Path(__file__).resolve().parents[2]
PACKS = ROOT / "modules/sound-packs"


def render(pack, cue):
    theme = scores.THEMES[pack]
    kind, play = theme.cues[cue]
    mix = synth.Mix(zlib.crc32(f"{pack}/{cue}".encode()))
    play(mix)
    theme.finish(mix)
    left, right, loudness = synth.finish(mix, scores.LOUDNESS[kind])
    interleaved = array.array("h", (
        round(max(-1.0, min(1.0, value)) * 32767) for pair in zip(left, right) for value in pair
    ))
    if sys.byteorder == "big":
        interleaved.byteswap()
    target = PACKS / pack / "sounds" / f"{cue}.oga"
    target.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as directory:
        plain = Path(directory) / "sound.wav"
        with wave.open(str(plain), "wb") as out:
            out.setnchannels(2)
            out.setsampwidth(2)
            out.setframerate(synth.RATE)
            out.writeframes(interleaved.tobytes())
        subprocess.run(
            ["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i", plain,
             "-map_metadata", "-1", "-fflags", "+bitexact", "-flags:a", "+bitexact",
             "-c:a", "libvorbis", "-q:a", "1", "-f", "ogg", target],
            check=True,
        )
    return pack, cue, kind, loudness


def measure(path):
    """Momentary loudness and true peak of one file, by ffmpeg's EBU R128 meter."""
    log = subprocess.run(
        ["ffmpeg", "-nostdin", "-hide_banner", "-nostats", "-i", path, "-af",
         "adelay=500:all=1,apad=pad_dur=0.6,ebur128=peak=true:framelog=info", "-f", "null", "-"],
        check=True, capture_output=True, text=True,
    ).stderr
    momentary = max(float(value) for value in re.findall(r"\bM:\s*(-?[\d.]+)", log))
    peak = float(re.findall(r"Peak:\s*(-?[\d.]+|-inf)", log)[-1])
    return momentary, peak


def manifest_cues(pack):
    manifest = json.loads((PACKS / pack / "module.json").read_text())
    return manifest["mesh"]["sound_pack"]["cues"]


def check(pack):
    failures = []
    levels = {}
    size = 0
    declared = {
        cue if isinstance(cue, str) else cue.get("file") for cue in manifest_cues(pack).values()
    } - {None}
    scored = {f"sounds/{cue}.oga" for cue in scores.THEMES[pack].cues}
    if declared != scored:
        failures.append(f"{pack}: manifest and scores differ: {sorted(declared ^ scored)}")
    for cue, (kind, _) in scores.THEMES[pack].cues.items():
        path = PACKS / pack / "sounds" / f"{cue}.oga"
        size += path.stat().st_size
        momentary, peak = measure(path)
        levels.setdefault(kind, []).append(momentary)
        if peak > -1:
            failures.append(f"{pack}/{cue}: true peak {peak} dBTP")
        if abs(momentary - scores.LOUDNESS[kind]) > 1.5:
            failures.append(f"{pack}/{cue}: {momentary} LUFS, {kind} is {scores.LOUDNESS[kind]}")
    summary = ", ".join(f"{kind} {min(v):.1f}..{max(v):.1f}" for kind, v in sorted(levels.items()))
    print(f"{pack}: {size // 1024} KiB; momentary LUFS: {summary}")
    return failures


def main():
    arguments = sys.argv[1:]
    checking = "--check" in arguments
    packs = [name for name in arguments if name != "--check"] or list(scores.THEMES)
    if checking:
        failures = [failure for pack in packs for failure in check(pack)]
        print("\n".join(failures))
        sys.exit(bool(failures))
    jobs = [(pack, cue) for pack in packs for cue in scores.THEMES[pack].cues]
    with ProcessPoolExecutor(max_workers=2) as pool:
        for pack, cue, kind, loudness in pool.map(render, *zip(*jobs)):
            print(f"{pack}/{cue}: {kind} {loudness:.1f} LUFS")


if __name__ == "__main__":
    main()

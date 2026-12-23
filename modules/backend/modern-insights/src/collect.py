"""Dark Modern's line-oriented data source. Only hourly app totals persist."""
import collections
import datetime as dt
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
from urllib.parse import urlencode

HOME = Path.home()
STORE = Path(os.getenv("XDG_STATE_HOME", HOME / ".local/state")) / "mesh/dark-modern"
HISTORY = STORE / "hours.json"


def command(*args):
    try:
        return subprocess.check_output(args, text=True, timeout=7, stderr=subprocess.DEVNULL).strip()
    except (OSError, subprocess.SubprocessError, UnicodeError):
        return ""


def get(url):
    try:
        return json.loads(command("curl", "-fsS", "--max-time", "5", "-A", "Mesh-DarkModern/1.0", url))
    except ValueError:
        return None


def quote():
    candles = get("https://api.exchange.coinbase.com/products/BTC-USD/candles?granularity=3600")
    if not isinstance(candles, list) or len(candles) < 25:
        backup = get("https://api.kraken.com/0/public/OHLC?pair=XBTUSD&interval=60")
        candles = (backup or {}).get("result", {}).get("XXBTZUSD", [])
        if len(candles) < 25:
            return {}
    values = [float(row[4]) for row in sorted(candles)[-25:]]
    return dict(price=f"${values[-1]:,.0f}", change=f"{(values[-1]/values[0]-1)*100:+.2f}%", values=values)


def contributions(today):
    days = collections.Counter()
    seen = set()
    for repo in (HOME / "projects").glob("*/.git"):
        if not repo.is_dir():
            continue
        log = command("git", "-C", str(repo.parent), "log", "--since=50 days ago",
                      "--format=%H %at", "--no-show-signature")
        for entry in log.splitlines():
            sha, _, stamp = entry.partition(" ")
            if stamp.isdigit() and sha not in seen:
                days[dt.date.fromtimestamp(int(stamp))] += 1
                seen.add(sha)
    return [days[today - dt.timedelta(days=i)] for i in reversed(range(49))]


def claude_turns():
    # Count assistant responses by ID, never send or store transcript contents.
    cutoff = dt.datetime.now(dt.timezone.utc) - dt.timedelta(hours=5)
    ids = set()
    for file in (HOME / ".claude/projects").glob("*/*.jsonl"):
        if file.stat().st_mtime < cutoff.timestamp():
            continue
        with file.open("rb") as stream:
            for line in stream:
                if b'"assistant"' not in line:
                    continue
                try:
                    row = json.loads(line)
                    if row.get("type") == "assistant" and dt.datetime.fromisoformat(row["timestamp"]) >= cutoff:
                        ids.add(row["message"]["id"])
                except (KeyError, ValueError, TypeError):
                    continue
    return len(ids)


def spotify():
    fields = command("playerctl", "-p", "spotify", "metadata", "--format",
                     "{{xesam:title}}\t{{xesam:artist}}\t{{mpris:length}}").split("\t")
    return fields if len(fields) == 3 and fields[2].isdigit() else []


def timed_lines(song):
    if not song:
        return {}
    title, artist, duration = song
    seconds = int(duration) / 1e6
    query = urlencode(dict(track_name=title, artist_name=artist))
    hits = get("https://lrclib.net/api/search?" + query)
    if not hits and ", " in artist:
        query = urlencode(dict(track_name=title, artist_name=artist.split(", ")[0]))
        hits = get("https://lrclib.net/api/search?" + query)
    if not isinstance(hits, list):
        return {}
    candidates = [s for s in hits if s.get("syncedLyrics") and s.get("trackName", "").casefold() == title.casefold()
                  and abs((s.get("duration") or 0) - seconds) < 5]
    if not candidates:
        return {}
    best = min(candidates, key=lambda s: abs(s["duration"] - seconds))
    lines = []
    for line in best["syncedLyrics"].splitlines():
        match = re.match(r"\[(\d+):(\d+(?:\.\d+)?)\]\s*(.*)", line)
        if match and match[3]:
            lines.append([int(match[1])*60 + float(match[2]), match[3][:160]])
    return dict(title=title, artist=artist, lines=lines[:300])


def sample_app():
    status = command("loginctl", "show-session", os.environ.get("XDG_SESSION_ID", "auto"),
                     "-p", "LockedHint", "-p", "IdleHint")
    if "LockedHint=no" not in status or "IdleHint=no" not in status:
        return ""
    try:
        return json.loads(command("hyprctl", "activewindow", "-j")).get("class", "")[:64]
    except (ValueError, AttributeError):
        return ""


def report(hours, now, days):
    start = now.date() - dt.timedelta(days=days - 1)
    bars = [0] * (24 if days == 1 else days)
    apps = collections.Counter()
    for key, counts in hours.items():
        moment = dt.datetime.fromisoformat(key)
        index = (moment.date() - start).days
        if 0 <= index < days:
            bars[moment.hour if days == 1 else index] += sum(counts.values())
            apps.update(counts)
    return dict(bars=bars, total=sum(bars), apps=apps.most_common(5))


def emit(key, data):
    print(key, json.dumps(data, separators=(",", ":"), ensure_ascii=False), sep="\t", flush=True)


def main():
    os.umask(0o077)
    STORE.mkdir(parents=True, exist_ok=True)
    try:
        hours = json.loads(HISTORY.read_text())
    except (OSError, ValueError):
        hours = {}
    last_app = last_cards = last_song = 0
    song = None
    retry_at = float("inf")
    while True:
        tick = time.monotonic()
        now = dt.datetime.now()
        if tick - last_app >= 15:
            app = sample_app()
            if app and last_app and tick - last_app < 40:
                bucket = hours.setdefault(now.isoformat(timespec="hours"), {})
                bucket[app] = bucket.get(app, 0) + round(tick - last_app)
                cutoff = (now.date() - dt.timedelta(days=29)).isoformat()
                hours = {k:v for k,v in hours.items() if k >= cutoff}
                tmp = HISTORY.with_suffix(".tmp")
                tmp.write_text(json.dumps(hours))
                tmp.replace(HISTORY)
            emit("usage", [report(hours, now, d) for d in (1, 7, 30)])
            last_app = tick
        if "spotify" in sys.argv and tick - last_song >= 5:
            current = spotify()
            if current != song or tick >= retry_at:
                song = current
                try:
                    result = timed_lines(song)
                except (TypeError, ValueError, AttributeError):
                    result = {}
                emit("lyrics", result)
                retry_at = tick + 300 if song and not result.get("lines") else float("inf")
            last_song = tick
        if tick - last_cards >= 300:
            try:
                market = quote()
            except (TypeError, ValueError, IndexError, KeyError, AttributeError, ZeroDivisionError):
                market = {}
            try:
                turns = claude_turns()
            except OSError:
                turns = None
            emit("cards", dict(commits=contributions(now.date()), turns=turns, **market))
            last_cards = tick
        time.sleep(5)


if __name__ == "__main__":
    main()

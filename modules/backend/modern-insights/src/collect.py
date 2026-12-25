"""Line-oriented source of local activity data. Only hourly app totals persist."""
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
# Seven weeks of days: the span of the activity and commit grids.
DAYS = 49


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


def contributions():
    """Commits per local calendar day across the workspace's repositories."""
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
    return days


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


def stored(raw):
    """The usable part of a stored history: hour keys mapping apps to seconds."""
    hours = {}
    for key, counts in raw.items() if isinstance(raw, dict) else ():
        try:
            moment = dt.datetime.fromisoformat(key)
        except (TypeError, ValueError):
            continue
        if moment.tzinfo is not None or not isinstance(counts, dict):
            continue
        apps = {app: seconds for app, seconds in counts.items()
                if isinstance(seconds, int) and not isinstance(seconds, bool) and seconds > 0}
        if apps:
            hours[moment.isoformat(timespec="hours")] = apps
    return hours


def credit(hours, now, seconds, app):
    """Add the `seconds` that ended at local `now` to the hours they fell in."""
    top = now.replace(minute=0, second=0, microsecond=0)
    after = min(seconds, int((now - top).total_seconds()))
    for moment, part in ((top - dt.timedelta(hours=1), seconds - after), (top, after)):
        if part > 0:
            bucket = hours.setdefault(moment.isoformat(timespec="hours"), {})
            bucket[app] = bucket.get(app, 0) + part


def prune(hours, today):
    cutoff = (today - dt.timedelta(days=DAYS - 1)).isoformat()
    return {key: counts for key, counts in hours.items() if key >= cutoff}


def history(hours, now, commit_days):
    """Daily totals ending today. `commit_days` is None until commits are counted."""
    today = now.date()
    commits = [] if commit_days is None else [
        commit_days[today - dt.timedelta(days=back)] for back in reversed(range(DAYS))]
    return dict(day=today.isoformat(), seconds=report(hours, now, DAYS)["bars"], commits=commits)


def emit(key, data):
    print(key, json.dumps(data, separators=(",", ":"), ensure_ascii=False), sep="\t", flush=True)


def main():
    os.umask(0o077)
    STORE.mkdir(parents=True, exist_ok=True)
    try:
        hours = stored(json.loads(HISTORY.read_text()))
    except (OSError, ValueError):
        hours = {}
    commit_days = None
    last_app = last_cards = last_song = 0
    song = None
    retry_at = float("inf")
    while True:
        tick = time.monotonic()
        now = dt.datetime.now()
        if tick - last_app >= 15:
            app = sample_app()
            if app and last_app and tick - last_app < 40:
                credit(hours, now, round(tick - last_app), app)
                hours = prune(hours, now.date())
                tmp = HISTORY.with_suffix(".tmp")
                tmp.write_text(json.dumps(hours))
                tmp.replace(HISTORY)
            emit("usage", [report(hours, now, d) for d in (1, 7, 30)])
            emit("history", history(hours, now, commit_days))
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
            commit_days = contributions()
            emit("history", history(hours, now, commit_days))
            try:
                emit("responses", claude_turns())
            except OSError:
                emit("responses", None)
            last_cards = tick
        time.sleep(5)


if __name__ == "__main__":
    main()
